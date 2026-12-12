//! Dictation state machine.
//!
//! Hold Caps Lock: record while held, paste on release.
//! Double-tap Caps Lock: hands-free; tap again (or click stop) to paste.
//! Esc or the cancel button: discard.

use std::{
    fs::OpenOptions,
    io::Write,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::json;
use tauri::{async_runtime::JoinHandle, AppHandle};
use tokio::{
    sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender},
    time::sleep,
};

use crate::{
    audio::Audio,
    dictionary, fit,
    hotkey::{self, Key},
    overlay::{self, View},
    paste, recordings, settings,
    settings::Settings,
    sounds, stt,
};

/// A press shorter than this is a tap, not a hold.
const TAP_MAX: Duration = Duration::from_millis(250);
/// Second tap must start within this window to enter hands-free mode.
const DOUBLE_TAP: Duration = Duration::from_millis(300);
/// Keep recording briefly after release so the last syllable isn't clipped.
const TAIL: Duration = Duration::from_millis(100);
/// Gemini Live sessions are capped at 10 minutes.
pub(crate) const HANDS_FREE_MAX: Duration = Duration::from_secs(9 * 60 + 50);
/// Gemini closes idle sessions after about 60 s.
const WARM_TTL: Duration = Duration::from_secs(45);
/// Below this RMS (-60 dBFS) the whole time, the microphone sent silence.
pub(crate) const SILENT: f32 = 0.001;
/// Finishing usually takes under a second; past this the pill says it's still working.
const STILL_WORKING_AFTER: Duration = Duration::from_secs(2);
/// A recording this long with audible mic input shouldn't be dropped if live returns empty.
const LONG_EMPTY_RETRY: Duration = Duration::from_secs(10);
/// A recording shorter than this without speech is usually a change of mind. A
/// longer silent one points at the microphone, so Settings opens.
const SHORT_HOLD: Duration = Duration::from_secs(2);
/// The text around the cursor is read from release; past this extra wait after the
/// transcript, the text pastes as Gemini wrote it.
const AROUND_WAIT: Duration = Duration::from_millis(150);
/// Hands-free warns with a tick this long before it pastes on its own.
pub(crate) const CAP_WARNING: Duration = Duration::from_secs(20);
/// Past this much hands-free speech, Esc or the cancel button asks for a second press.
const DISCARD_CONFIRM_AFTER: Duration = Duration::from_secs(10);
/// How long the "Esc again to discard" prompt waits for that second press.
const DISCARD_CONFIRM: Duration = Duration::from_millis(2500);

/// One soft tick shortly before hands-free reaches its cap.
fn warn_before_cap(ctx: &Ctx, id: u64) {
    let shared = ctx.shared.clone();
    tauri::async_runtime::spawn(async move {
        sleep(HANDS_FREE_MAX - CAP_WARNING).await;
        let still_recording = shared.recording.load(Ordering::SeqCst) == id && hotkey::ESC_ARMED.load(Ordering::Relaxed);
        if still_recording && shared.finishing.load(Ordering::SeqCst) != id && shared.settings.read().unwrap().sounds {
            sounds::warn();
        }
    });
}

pub enum Event {
    Key(Key),
    Stop,
    Cancel,
    AudioError(String),
    /// A failure from outside a dictation, such as the tray menu.
    Fail(String),
    /// A message from outside a dictation, such as the tray menu.
    Notice(String),
    Timer,
}

pub struct Shared {
    pub settings: RwLock<Settings>,
    pub dict: dictionary::Store,
    pub key: RwLock<Option<String>>,
    warm: Mutex<Option<(Instant, stt::Ws)>>,
    overlay_gen: AtomicU64,
    /// Id of the newest recording, so a slow one never touches the next.
    recording: AtomicU64,
    /// The last problem only Settings can fix, shown there until it's dealt with.
    problem: Mutex<Option<Problem>>,
    /// Id of the recording waiting on Gemini, or 0; Esc abandons it.
    finishing: AtomicU64,
    /// Every recording the user dropped while it waited on Gemini.
    abandoned: Mutex<std::collections::HashSet<u64>>,
    /// Saved failed recordings currently being retried, so double-clicks don't duplicate work.
    retrying_failed: Mutex<std::collections::HashSet<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ProblemArea {
    Key,
    Mic,
    Startup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ProblemFix {
    Privacy,
    Sound,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Problem {
    /// The Settings section this problem belongs to.
    pub area: ProblemArea,
    pub text: String,
    /// The system settings page that fixes it.
    pub fix: Option<ProblemFix>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RetryResult {
    #[cfg_attr(test, ts(type = "number"))]
    pub words: usize,
    pub message: String,
}

impl Shared {
    pub fn new(settings: Settings, dict: dictionary::Store, key: Option<String>) -> Self {
        Shared {
            settings: RwLock::new(settings),
            dict,
            key: RwLock::new(key),
            warm: Mutex::new(None),
            overlay_gen: AtomicU64::new(0),
            recording: AtomicU64::new(0),
            problem: Mutex::new(None),
            finishing: AtomicU64::new(0),
            abandoned: Mutex::new(Default::default()),
            retrying_failed: Mutex::new(Default::default()),
        }
    }

    pub fn problem(&self) -> Option<Problem> {
        self.problem.lock().unwrap().clone()
    }

    /// Clears the problem shown in one Settings section once the user acts on it.
    pub fn clear_problem(&self, area: ProblemArea) {
        let mut problem = self.problem.lock().unwrap();
        if problem.as_ref().is_some_and(|p| p.area == area) {
            *problem = None;
        }
    }

    pub fn set_problem(&self, area: ProblemArea, text: &str) {
        let fix = match (area, text.contains("blocking")) {
            (ProblemArea::Mic, true) => Some(ProblemFix::Privacy),
            (ProblemArea::Mic, false) => Some(ProblemFix::Sound),
            _ => None,
        };
        *self.problem.lock().unwrap() = Some(Problem { area, text: text.into(), fix });
    }

    /// Drop the ready connection, e.g. after the dictionary or key changes.
    pub fn invalidate_warm(&self) {
        self.warm.lock().unwrap().take();
    }

    fn config(&self) -> Option<stt::Config> {
        let key = self.key.read().unwrap().clone()?;
        Some(stt::Config {
            key,
            smart: self.settings.read().unwrap().smart_formatting,
            vocabulary: self.dict.current().vocabulary(),
        })
    }
}

enum Phase {
    Idle,
    Holding(Instant),
    TapPending(Instant),
    HandsFree(Instant),
}

struct Recording {
    ctrl: UnboundedSender<stt::Ctrl>,
    session: JoinHandle<std::result::Result<Option<String>, stt::SessionError>>,
    levels: JoinHandle<()>,
    started: Instant,
    warm_age: Option<Duration>,
    /// Loudest level seen, as f32 bits.
    peak: Arc<AtomicU32>,
    id: u64,
    /// Everything recorded, so a dropped connection can be retried or saved.
    tape: Arc<Mutex<Vec<i16>>>,
    tape_writer: JoinHandle<()>,
    cfg: stt::Config,
    /// The microphone disconnected before the user stopped.
    mic_lost: bool,
    /// Hands-free reached its time limit and stopped on its own.
    capped: bool,
}

struct Ctx {
    app: AppHandle,
    shared: Arc<Shared>,
    audio: Arc<Audio>,
}

impl Ctx {
    fn show(&self, state: overlay::State, text: Option<String>) -> u64 {
        self.show_tone(state, text, None)
    }

    fn show_tone(&self, state: overlay::State, text: Option<String>, tone: Option<overlay::Tone>) -> u64 {
        let generation = self.shared.overlay_gen.fetch_add(1, Ordering::SeqCst) + 1;
        overlay::show(&self.app, View { state, text, tone });
        generation
    }

    fn notice(&self, text: impl Into<String>, ms: u64, tone: Option<overlay::Tone>) {
        let generation = self.show_tone(overlay::State::Info, Some(text.into()), tone);
        hide_later(self.app.clone(), self.shared.clone(), generation, ms);
    }

    /// A neutral message.
    fn flash(&self, text: impl Into<String>, ms: u64) {
        self.notice(text, ms, None);
    }

    /// Something worked, such as adding a word.
    fn ok(&self, text: impl Into<String>, ms: u64) {
        self.notice(text, ms, Some(overlay::Tone::Ok));
    }

    /// Something went wrong: a "!" and the error tick.
    fn fail(&self, text: impl Into<String>, ms: u64) {
        if self.shared.settings.read().unwrap().sounds {
            sounds::error();
        }
        self.notice(text, ms, Some(overlay::Tone::Error));
    }

    /// A failure only Settings can fix: flash it, remember it there, and open Settings.
    fn fail_in_settings(&self, area: ProblemArea, flash: &str, detail: &str) {
        self.shared.set_problem(area, detail);
        self.fail(flash, 3500);
        crate::show_settings(&self.app);
    }

    fn hide(&self) {
        self.shared.overlay_gen.fetch_add(1, Ordering::SeqCst);
        overlay::hide(&self.app);
    }
}

fn hide_later(app: AppHandle, shared: Arc<Shared>, generation: u64, ms: u64) {
    tauri::async_runtime::spawn(async move {
        sleep(Duration::from_millis(ms)).await;
        if shared.overlay_gen.load(Ordering::SeqCst) == generation {
            overlay::hide(&app);
        }
    });
}

pub async fn run(app: AppHandle, shared: Arc<Shared>, audio: Arc<Audio>, mut rx: UnboundedReceiver<Event>) {
    let ctx = Ctx { app, shared, audio };
    let mut phase = Phase::Idle;
    let mut rec: Option<Recording> = None;
    let mut ignore_next_up = false;
    let mut discard_asked: Option<Instant> = None;

    loop {
        let deadline = match phase {
            Phase::TapPending(d) => Some(d),
            Phase::HandsFree(started) => Some(started + HANDS_FREE_MAX),
            _ => None,
        };
        let event = tokio::select! {
            ev = rx.recv() => match ev { Some(ev) => ev, None => break },
            _ = async { match deadline {
                Some(d) => tokio::time::sleep_until(d.into()).await,
                None => std::future::pending().await,
            } } => Event::Timer,
        };

        match event {
            Event::Key(Key::CapsDown) => match phase {
                Phase::Idle => {
                    rec = begin(&ctx);
                    if rec.is_some() {
                        phase = Phase::Holding(Instant::now());
                    }
                }
                Phase::TapPending(_) => {
                    phase = Phase::HandsFree(Instant::now());
                    ignore_next_up = true;
                    // A second tick confirms hands-free without looking.
                    if ctx.shared.settings.read().unwrap().sounds {
                        sounds::start();
                    }
                    ctx.show(overlay::State::Handsfree, None);
                    warn_before_cap(&ctx, ctx.shared.recording.load(Ordering::SeqCst));
                }
                Phase::HandsFree(_) => {
                    ignore_next_up = true;
                    if let Some(r) = rec.take() {
                        finish(&ctx, r);
                    }
                    phase = Phase::Idle;
                }
                Phase::Holding(_) => {}
            },
            Event::Key(Key::CapsUp) => {
                if std::mem::take(&mut ignore_next_up) {
                    continue;
                }
                if let Phase::Holding(since) = phase {
                    if since.elapsed() < TAP_MAX {
                        phase = Phase::TapPending(Instant::now() + DOUBLE_TAP);
                    } else {
                        if let Some(r) = rec.take() {
                            finish(&ctx, r);
                        }
                        phase = Phase::Idle;
                    }
                }
            }
            // A click on the pill only means something in hands-free; checking the
            // phase first keeps a late click from taking a newer recording.
            Event::Stop => {
                if matches!(phase, Phase::HandsFree(_)) {
                    if let Some(r) = rec.take() {
                        finish(&ctx, r);
                    }
                    phase = Phase::Idle;
                }
            }
            Event::Timer => match phase {
                Phase::TapPending(_) => {
                    if let Some(r) = rec.take() {
                        cancel(&ctx, r);
                    }
                    phase = Phase::Idle;
                }
                Phase::HandsFree(_) => {
                    if let Some(mut r) = rec.take() {
                        r.capped = true;
                        finish(&ctx, r);
                    }
                    phase = Phase::Idle;
                }
                _ => {}
            },
            Event::Key(Key::Escape) | Event::Cancel => {
                let sounds = ctx.shared.settings.read().unwrap().sounds;
                // A long hands-free recording takes a second press to throw away.
                if let (Phase::HandsFree(started), Some(_)) = (&phase, &rec) {
                    let asked_recently = discard_asked.is_some_and(|at: Instant| at.elapsed() < DISCARD_CONFIRM);
                    if started.elapsed() > DISCARD_CONFIRM_AFTER && !asked_recently {
                        discard_asked = Some(Instant::now());
                        let generation = ctx.show_tone(
                            overlay::State::Handsfree,
                            Some("Esc again to discard".into()),
                            Some(overlay::Tone::Error),
                        );
                        let (app, shared) = (ctx.app.clone(), ctx.shared.clone());
                        tauri::async_runtime::spawn(async move {
                            sleep(DISCARD_CONFIRM).await;
                            if shared.overlay_gen.load(Ordering::SeqCst) == generation {
                                shared.overlay_gen.fetch_add(1, Ordering::SeqCst);
                                overlay::show(&app, View { state: overlay::State::Handsfree, text: None, tone: None });
                            }
                        });
                        continue;
                    }
                }
                discard_asked = None;
                if let Some(r) = rec.take() {
                    if sounds {
                        sounds::cancel();
                    }
                    cancel(&ctx, r);
                } else {
                    // Still waiting on Gemini: drop that result.
                    let waiting = ctx.shared.finishing.swap(0, Ordering::SeqCst);
                    if waiting != 0 {
                        ctx.shared.abandoned.lock().unwrap().insert(waiting);
                        hotkey::ESC_ARMED.store(false, Ordering::Relaxed);
                        if sounds {
                            sounds::cancel();
                        }
                        ctx.hide();
                    }
                }
                phase = Phase::Idle;
            }
            // Never over a recording in progress; it's logged either way.
            Event::Fail(message) => {
                if rec.is_none() {
                    ctx.fail(message, 3000);
                }
            }
            Event::Notice(message) => {
                if rec.is_none() {
                    ctx.flash(message, 3000);
                }
            }
            Event::AudioError(message) => {
                log_error(&anyhow::anyhow!("microphone: {message}"), Duration::ZERO, None);
                let (flash, detail) = friendly_audio(&message);
                match rec.take() {
                    // The mic went away mid-dictation: paste what it heard.
                    Some(mut r) if f32::from_bits(r.peak.load(Ordering::Relaxed)) >= SILENT => {
                        r.mic_lost = true;
                        ctx.shared.set_problem(ProblemArea::Mic, &detail);
                        finish(&ctx, r);
                    }
                    other => {
                        if let Some(r) = other {
                            cancel(&ctx, r);
                        }
                        ctx.fail_in_settings(ProblemArea::Mic, &flash, &detail);
                    }
                }
                phase = Phase::Idle;
            }
            Event::Key(Key::AddSelection) => {
                if matches!(phase, Phase::Idle) {
                    add_selection(&ctx);
                }
            }
        }
    }
}

fn begin(ctx: &Ctx) -> Option<Recording> {
    let Some(cfg) = ctx.shared.config() else {
        ctx.fail("Add your Gemini key in Settings", 2500);
        crate::show_settings(&ctx.app);
        return None;
    };
    // Recording with a key Gemini already rejected would only lose the speech.
    if ctx.shared.problem().is_some_and(|p| p.area == ProblemArea::Key) {
        ctx.fail("Replace your Gemini key in Settings", 3000);
        crate::show_settings(&ctx.app);
        return None;
    }
    if ctx.shared.settings.read().unwrap().sounds {
        sounds::start();
    }
    hotkey::ESC_ARMED.store(true, Ordering::Relaxed);
    let id = ctx.shared.recording.fetch_add(1, Ordering::SeqCst) + 1;
    ctx.show(overlay::State::Listening, None);

    // The microphone feeds a tape as well as the session, for retry and recovery.
    let (mic_tx, mut mic_rx) = unbounded_channel::<Vec<i16>>();
    let (audio_tx, audio_rx) = unbounded_channel();
    let tape = Arc::new(Mutex::new(Vec::new()));
    let tape_sink = tape.clone();
    let tape_writer = tauri::async_runtime::spawn(async move {
        while let Some(chunk) = mic_rx.recv().await {
            tape_sink.lock().unwrap().extend_from_slice(&chunk);
            let _ = audio_tx.send(chunk);
        }
    });
    ctx.audio.start(mic_tx);

    let warm = ctx.shared.warm.lock().unwrap().take().filter(|(at, _)| at.elapsed() < WARM_TTL);
    let warm_age = warm.as_ref().map(|(at, _)| at.elapsed());
    let smart = cfg.smart;
    let retry_cfg = cfg.clone();
    let conn = async move {
        match warm {
            Some((_, ws)) => Ok(ws),
            None => stt::connect(cfg).await,
        }
    };
    let (ctrl_tx, ctrl_rx) = unbounded_channel();
    let session = tauri::async_runtime::spawn(stt::run_session(conn, audio_rx, ctrl_rx, smart));

    let app = ctx.app.clone();
    let audio = ctx.audio.clone();
    let peak = Arc::new(AtomicU32::new(0));
    let peak_levels = peak.clone();
    let levels = tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        loop {
            tick.tick().await;
            let level = audio.level();
            // Non-negative floats order the same as their bit patterns.
            peak_levels.fetch_max(level.to_bits(), Ordering::Relaxed);
            overlay::level(&app, level);
        }
    });

    Some(Recording {
        ctrl: ctrl_tx,
        session,
        levels,
        started: Instant::now(),
        warm_age,
        peak,
        id,
        tape,
        tape_writer,
        cfg: retry_cfg,
        mic_lost: false,
        capped: false,
    })
}

fn cancel(ctx: &Ctx, rec: Recording) {
    hotkey::ESC_ARMED.store(false, Ordering::Relaxed);
    rec.levels.abort();
    ctx.audio.stop();
    let _ = rec.ctrl.send(stt::Ctrl::Cancel);
    ctx.hide();
}

fn finish(ctx: &Ctx, rec: Recording) {
    rec.levels.abort();
    // Gemini never ends a turn of pure silence, so catch a dead microphone here.
    if f32::from_bits(rec.peak.load(Ordering::Relaxed)) < SILENT {
        hotkey::ESC_ARMED.store(false, Ordering::Relaxed);
        ctx.audio.stop();
        let _ = rec.ctrl.send(stt::Ctrl::Cancel);
        if rec.started.elapsed() < SHORT_HOLD {
            return ctx.fail("No sound. Is the mic muted?", 2000);
        }
        return ctx.fail_in_settings(
            ProblemArea::Mic,
            "No sound. Pick a mic in Settings",
            "No sound came from this microphone. Pick another one, or check that it isn't muted.",
        );
    }
    // Esc stays armed while waiting, so a slow result can be dropped.
    ctx.shared.finishing.store(rec.id, Ordering::SeqCst);
    let settings = ctx.shared.settings.read().unwrap().clone();
    if settings.sounds {
        sounds::stop();
    }
    let finishing = ctx.show(overlay::State::Finishing, None);
    let released = Instant::now();
    let spoken = rec.started.elapsed();
    // Text goes to the window the user released in, never one they switched to since.
    let target = paste::foreground();
    // Read while Gemini finishes, so it costs no time. A terminal's text is its
    // screen, not a sentence to fit into.
    let around = (!target.own && !target.is_terminal()).then(paste::read_around);
    let (app, shared, audio) = (ctx.app.clone(), ctx.shared.clone(), ctx.audio.clone());

    // A long wait gets words, so it never looks stuck.
    let slow = Ctx { app: ctx.app.clone(), shared: ctx.shared.clone(), audio: ctx.audio.clone() };
    tauri::async_runtime::spawn(async move {
        sleep(STILL_WORKING_AFTER).await;
        if slow.shared.overlay_gen.load(Ordering::SeqCst) == finishing {
            slow.show(overlay::State::Finishing, Some("Still working…".into()));
        }
    });

    tauri::async_runtime::spawn(async move {
        let current = |shared: &Shared| shared.recording.load(Ordering::SeqCst) == rec.id;
        sleep(TAIL).await;
        if current(&shared) {
            audio.stop();
        }
        let _ = rec.ctrl.send(stt::Ctrl::Finish);
        let live_result = rec.session.await;
        let dropped = |shared: &Shared| shared.abandoned.lock().unwrap().contains(&rec.id);
        let mut partial: Option<String> = None;
        let mut recorded: Option<Vec<i16>> = None;
        let mut tape_writer = Some(rec.tape_writer);

        let result: Result<anyhow::Result<Option<String>>, _> = match live_result {
            Ok(Ok(Some(text))) if text.is_empty() && spoken >= LONG_EMPTY_RETRY && !dropped(&shared) => {
                let err = anyhow::anyhow!("Gemini returned an empty transcript for a long recording");
                log_error(&err, spoken, rec.warm_age);
                let samples = drain_tape(&rec.tape, &mut tape_writer).await;
                if samples.is_empty() {
                    Ok(Ok(Some(String::new())))
                } else {
                    if current(&shared) {
                        let ctx = Ctx { app: app.clone(), shared: shared.clone(), audio: audio.clone() };
                        ctx.show(overlay::State::Finishing, Some("Retrying…".into()));
                    }
                    let retry_res = retry(rec.cfg.clone(), &samples).await;
                    recorded = Some(samples);
                    match retry_res {
                        Ok(text) => Ok(Ok(Some(text))),
                        Err(e) => {
                            log_error(&e, spoken, None);
                            Ok(Err(e))
                        }
                    }
                }
            }
            Ok(Ok(opt)) => Ok(Ok(opt)),
            Ok(Err(se)) => {
                partial = se.partial;
                log_error(&se.error, spoken, rec.warm_age);
                if dropped(&shared) {
                    Ok(Err(se.error))
                } else {
                    let samples = drain_tape(&rec.tape, &mut tape_writer).await;
                    if retryable(&se.error) && !samples.is_empty() {
                        if current(&shared) {
                            let ctx = Ctx { app: app.clone(), shared: shared.clone(), audio: audio.clone() };
                            ctx.show(overlay::State::Finishing, Some("Retrying…".into()));
                        }
                        let retry_res = retry(rec.cfg.clone(), &samples).await;
                        recorded = Some(samples);
                        match retry_res {
                            Ok(text) => Ok(Ok(Some(text))),
                            Err(e) => {
                                log_error(&e, spoken, None);
                                Ok(Err(e))
                            }
                        }
                    } else {
                        if !samples.is_empty() {
                            recorded = Some(samples);
                        }
                        Ok(Err(se.error))
                    }
                }
            }
            Err(join_err) => {
                if !dropped(&shared) {
                    let samples = drain_tape(&rec.tape, &mut tape_writer).await;
                    if !samples.is_empty() {
                        recorded = Some(samples);
                    }
                }
                Err(join_err)
            }
        };

        let transcribed_ms = released.elapsed().as_millis();
        prewarm(shared.clone());
        if shared.abandoned.lock().unwrap().remove(&rec.id) {
            return;
        }
        let _ = shared.finishing.compare_exchange(rec.id, 0, Ordering::SeqCst, Ordering::SeqCst);
        if current(&shared) {
            hotkey::ESC_ARMED.store(false, Ordering::Relaxed);
        }

        // Persist failed audio before checking `visible`, so starting another
        // dictation never silently discards a failed recording's audio.
        let failed = matches!(result, Ok(Err(_)) | Err(_));
        let saved_audio = if failed {
            if let Some(samples) = recorded.take() {
                let saved = tokio::task::spawn_blocking(move || recordings::save(&samples))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some();
                if saved {
                    crate::refresh_tray_failed(&app);
                }
                saved
            } else {
                false
            }
        } else {
            false
        };

        let ctx = Ctx { app, shared, audio };
        let visible = current(&ctx.shared);
        let text = match result {
            Ok(Ok(Some(text))) if !text.is_empty() => text,
            Ok(Ok(None)) => return,
            Ok(Ok(Some(_))) if !visible => return,
            Ok(Ok(Some(_))) if spoken < SHORT_HOLD => {
                if settings.sounds {
                    sounds::cancel();
                }
                return ctx.hide();
            }
            Ok(Ok(Some(_))) => return ctx.fail("Didn't catch that. Try again", 2000),
            // Only if this key is still the saved one; a key replaced meanwhile is fine.
            Ok(Err(e)) if e.to_string().contains("API key") => {
                if ctx.shared.key.read().unwrap().as_deref() != Some(rec.cfg.key.as_str()) {
                    return;
                }
                crate::set_tray_tooltip(&ctx.app, crate::Tooltip::Rejected);
                if !visible {
                    ctx.shared.set_problem(
                        ProblemArea::Key,
                        "Gemini rejected this key during your last dictation. Paste a new one.",
                    );
                    return;
                }
                let flash = if saved_audio {
                    "Key rejected. Saved in Settings"
                } else {
                    "Gemini rejected your key. See Settings"
                };
                return ctx.fail_in_settings(
                    ProblemArea::Key,
                    flash,
                    "Gemini rejected this key during your last dictation. Paste a new one.",
                );
            }
            Ok(Err(e)) => {
                let partial_copied = copy_partial(&ctx.shared, partial).await;
                if !visible {
                    return;
                }
                return ctx.fail(failure_flash(&e, saved_audio, partial_copied), 3500);
            }
            Err(_) => {
                let partial_copied = copy_partial(&ctx.shared, partial).await;
                if !visible {
                    return;
                }
                let msg = if partial_copied && saved_audio {
                    "Partial copied. Retry in tray".to_string()
                } else if saved_audio {
                    "Failed. Audio saved to retry".to_string()
                } else {
                    "Something went wrong. Try again".to_string()
                };
                return ctx.fail(msg, 3000);
            }
        };
        // A transcript from the newest dictation means the key and mic work again;
        // an older one says nothing about a problem a newer one found.
        if visible {
            ctx.shared.clear_problem(ProblemArea::Key);
            if !rec.mic_lost {
                ctx.shared.clear_problem(ProblemArea::Mic);
            }
        }
        let dict = ctx.shared.dict.current();
        let mic_lost = rec.mic_lost;
        let around = match around {
            Some(rx) => tokio::time::timeout(AROUND_WAIT, rx).await.ok().and_then(Result::ok).flatten(),
            None => None,
        };
        let outcome = tokio::task::spawn_blocking(move || {
            let mut text = dict.apply(&text);
            if let Some(around) = &around {
                text = fit::fit(&text, around, &dict.terms);
            }
            if settings.single_line_terminals && target.is_terminal() {
                text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            // Dictate's own windows, such as the Settings key field, never get text, and
            // a recording the mic ended on its own never pastes into whatever has focus.
            let outcome = if target.own || mic_lost || !paste::foreground().same_window(&target) {
                paste::copy(&text).map(|_| paste::Outcome::Moved)
            } else {
                paste::paste(&text, &target)
            };
            // If the paste itself failed, the text should still end up somewhere.
            let outcome = outcome.or_else(|_| paste::copy(&text).map(|_| paste::Outcome::CopiedOnly));
            (target, text, outcome)
        })
        .await;

        let Ok((target, text, outcome)) = outcome else { return };
        let total_ms = released.elapsed().as_millis();
        let words = text.split_whitespace().count();
        let count = if words == 1 { "1 word".to_string() } else { format!("{words} words") };
        log_history(&target.app, spoken, transcribed_ms, total_ms, &text);
        if !current(&ctx.shared) {
            return;
        }
        match outcome {
            Ok(paste::Outcome::Moved) if mic_lost => {
                ctx.fail(format!("Mic lost. {} pastes {count}", paste::MANUAL_PASTE), 4000)
            }
            Ok(paste::Outcome::Pasted) if rec.capped => {
                let generation = ctx.show(overlay::State::Done, Some(format!("10-min limit. Pasted {count}")));
                hide_later(ctx.app.clone(), ctx.shared.clone(), generation, 3000);
            }
            Ok(paste::Outcome::Pasted) => {
                let generation = ctx.show(overlay::State::Done, Some(count));
                hide_later(ctx.app.clone(), ctx.shared.clone(), generation, 700);
            }
            // Focus moved, so the shortcut for the original app may be wrong.
            Ok(paste::Outcome::Moved) => ctx.flash(format!("Focus moved. Press {} to paste", paste::MANUAL_PASTE), 3500),
            Ok(paste::Outcome::CopiedOnly) => ctx.flash(format!("Copied. Press {} to paste", target.paste_shortcut()), 3500),
            Err(_) => ctx.fail("Couldn't paste. Try again", 2500),
        }
    });
}

/// Waits briefly for the last microphone tail chunk to reach `tape`, then takes it.
async fn drain_tape(tape: &Arc<Mutex<Vec<i16>>>, writer: &mut Option<JoinHandle<()>>) -> Vec<i16> {
    if let Some(handle) = writer.take() {
        let _ = tokio::time::timeout(Duration::from_millis(150), handle).await;
    }
    std::mem::take(&mut *tape.lock().unwrap())
}

async fn copy_partial(shared: &Arc<Shared>, partial: Option<String>) -> bool {
    let Some(raw) = partial.filter(|s| !s.trim().is_empty()) else { return false };
    let dict = shared.dict.current();
    let text = dict.apply(&raw);
    tokio::task::spawn_blocking(move || paste::copy(&text).is_ok())
        .await
        .unwrap_or(false)
}

fn failure_flash(e: &anyhow::Error, saved_audio: bool, partial_copied: bool) -> String {
    if partial_copied && saved_audio {
        return "Partial copied. Retry in tray".into();
    }
    if partial_copied {
        return format!("Partial copied. {} to paste", paste::MANUAL_PASTE);
    }
    if !saved_audio {
        return friendly(e);
    }
    let text = e.to_string();
    if text.contains("too long") {
        "Timed out. Audio saved to retry".into()
    } else if text.contains("rate limit") {
        "Rate limited. Audio saved".into()
    } else if text.contains("dns") || text.contains("connect") || text.contains("os error") || text.contains("closed") {
        "Can't reach Gemini. Audio saved".into()
    } else {
        "Failed. Audio saved to retry".into()
    }
}

/// Errors where a fresh transcription attempt is likely to work.
fn retryable(e: &anyhow::Error) -> bool {
    let text = e.to_string();
    !text.contains("API key") && !text.contains("Gemini error")
}

/// Retries a complete recording via Gemini Transcribe 1 batch HTTP API, avoiding
/// the Live WebSocket's real-time stream pacing limit.
async fn retry(cfg: stt::Config, samples: &[i16]) -> anyhow::Result<String> {
    let wav = recordings::encode_wav(samples);
    stt::transcribe_wav(cfg, wav).await
}

/// Manually retries a saved failed recording (from the tray menu or Settings),
/// copying the recovered transcript to the clipboard and deleting the WAV on success.
pub async fn retry_failed(
    app: AppHandle,
    shared: Arc<Shared>,
    audio: Arc<Audio>,
    id: String,
    show_overlay: bool,
) -> Result<RetryResult, String> {
    let ctx = Ctx { app: app.clone(), shared: shared.clone(), audio };
    let Some(cfg) = shared.config() else {
        if show_overlay {
            ctx.fail("Add your Gemini key in Settings", 2500);
        }
        crate::show_settings(&app);
        return Err("Add your Gemini key in Settings".into());
    };
    if shared.problem().is_some_and(|p| p.area == ProblemArea::Key) {
        if show_overlay {
            ctx.fail("Replace your Gemini key in Settings", 3000);
        }
        crate::show_settings(&app);
        return Err("Replace your Gemini key in Settings".into());
    }
    {
        let mut active = shared.retrying_failed.lock().unwrap();
        if !active.insert(id.clone()) {
            return Err("Already retrying this recording".into());
        }
    }
    struct RetryGuard {
        shared: Arc<Shared>,
        id: String,
    }
    impl Drop for RetryGuard {
        fn drop(&mut self) {
            self.shared.retrying_failed.lock().unwrap().remove(&self.id);
        }
    }
    let _guard = RetryGuard { shared: shared.clone(), id: id.clone() };

    let load_id = id.clone();
    let wav = match tokio::task::spawn_blocking(move || recordings::load_wav(&load_id)).await {
        Ok(Ok(wav)) => wav,
        _ => {
            crate::refresh_tray_failed(&app);
            if show_overlay {
                ctx.fail("Recording no longer exists", 2500);
            }
            return Err("Recording no longer exists".into());
        }
    };

    let spoken = Duration::from_millis(recordings::duration_ms_of_wav(&wav) as u64);
    let start_rec = shared.recording.load(Ordering::SeqCst);
    let pill_free = || {
        show_overlay
            && shared.recording.load(Ordering::SeqCst) == start_rec
            && shared.finishing.load(Ordering::SeqCst) == 0
    };
    if pill_free() {
        let generation = ctx.show(overlay::State::Finishing, Some("Retrying…".into()));
        let slow = Ctx { app: app.clone(), shared: shared.clone(), audio: ctx.audio.clone() };
        tauri::async_runtime::spawn(async move {
            sleep(STILL_WORKING_AFTER).await;
            if slow.shared.overlay_gen.load(Ordering::SeqCst) == generation {
                slow.show(overlay::State::Finishing, Some("Still working…".into()));
            }
        });
    }

    let started = Instant::now();
    let key_used = cfg.key.clone();
    let raw = match stt::transcribe_wav(cfg, wav).await {
        Ok(text) => text,
        Err(e) => {
            log_error(&e, spoken, None);
            if e.to_string().contains("API key") {
                if shared.key.read().unwrap().as_deref() == Some(key_used.as_str()) {
                    crate::set_tray_tooltip(&app, crate::Tooltip::Rejected);
                    shared.set_problem(
                        ProblemArea::Key,
                        "Gemini rejected this key during your last dictation. Paste a new one.",
                    );
                    if pill_free() {
                        ctx.fail("Gemini rejected your key. See Settings", 3500);
                    }
                    crate::show_settings(&app);
                }
                return Err("Gemini rejected your API key".into());
            }
            let msg = friendly(&e);
            if pill_free() {
                ctx.fail(&msg, 3000);
            }
            return Err(msg);
        }
    };

    if raw.trim().is_empty() {
        let msg = "No speech found in recording".to_string();
        if pill_free() {
            ctx.fail(&msg, 2500);
        }
        return Err(msg);
    }

    shared.clear_problem(ProblemArea::Key);
    let dict = shared.dict.current();
    let text = dict.apply(&raw);
    let text_for_copy = text.clone();
    let copied = tokio::task::spawn_blocking(move || paste::copy(&text_for_copy).is_ok())
        .await
        .unwrap_or(false);
    let elapsed_ms = started.elapsed().as_millis();
    log_history("retry", spoken, elapsed_ms, elapsed_ms, &text);

    let del_id = id.clone();
    let _ = tokio::task::spawn_blocking(move || recordings::delete(&del_id)).await;
    crate::refresh_tray_failed(&app);

    let words = text.split_whitespace().count();
    let count = if words == 1 { "1 word".to_string() } else { format!("{words} words") };
    let message = if copied {
        format!("Copied {count}. Press {} to paste", paste::MANUAL_PASTE)
    } else {
        format!("Saved {count}. Copy last from tray")
    };
    if pill_free() {
        let flash = if copied {
            let full = format!("Copied {count}. {} to paste", paste::MANUAL_PASTE);
            if full.chars().count() <= 36 {
                full
            } else {
                format!("Copied. Press {} to paste", paste::MANUAL_PASTE)
            }
        } else {
            "Saved. Copy last from tray".to_string()
        };
        ctx.ok(flash, 3500);
    }
    Ok(RetryResult { words, message })
}

fn prewarm(shared: Arc<Shared>) {
    let Some(cfg) = shared.config() else { return };
    tauri::async_runtime::spawn(async move {
        if let Ok(ws) = stt::connect(cfg).await {
            *shared.warm.lock().unwrap() = Some((Instant::now(), ws));
        }
    });
}

fn friendly(e: &anyhow::Error) -> String {
    let text = e.to_string();
    if text.contains("API key") {
        "Gemini rejected your API key".into()
    } else if text.contains("too long") {
        "Gemini took too long. Try again".into()
    } else if text.contains("rate limit") {
        "Gemini rate limited. Try again".into()
    } else if text.contains("closed the connection") {
        "Connection dropped. Try again".into()
    } else if text.contains("dns") || text.contains("connect") || text.contains("os error") {
        "Can't reach Gemini. Check internet".into()
    } else {
        "Transcription failed. Try again".into()
    }
}

/// The microphone's own errors are technical. Returns the flash, and the fuller
/// explanation Settings shows under the microphone picker.
fn friendly_audio(message: &str) -> (String, String) {
    let lower = message.to_lowercase();
    let mac = cfg!(target_os = "macos");
    if lower.contains("no microphone") {
        ("No microphone found. Plug one in".into(), "No microphone is connected. Plug one in, then try again.".into())
    } else if lower.contains("denied") || lower.contains("0x80070005") || lower.contains("permission") {
        let detail = if mac {
            "macOS is blocking the microphone. Allow Dictate in System Settings › Privacy & Security › Microphone."
        } else {
            "Windows is blocking the microphone. Turn on microphone access for desktop apps in Windows Settings › Privacy & security › Microphone."
        };
        (format!("Mic blocked. Check {} privacy", if mac { "macOS" } else { "Windows" }), detail.into())
    } else if lower.contains("no longer available") || lower.contains("not available") {
        ("Mic disconnected. Pick one in Settings".into(), "The microphone disconnected. Plug it back in or pick another one.".into())
    } else {
        ("Mic unavailable. Pick one in Settings".into(), "The microphone couldn't be opened. Pick another one, or check that no other app holds it.".into())
    }
}

/// Caps a dictionary term for the overlay, which also cuts it to the pill's width.
fn short_term(term: &str) -> String {
    const MAX: usize = 40;
    if term.chars().count() <= MAX {
        term.to_string()
    } else {
        format!("{}…", term.chars().take(MAX - 1).collect::<String>().trim_end())
    }
}

fn add_selection(ctx: &Ctx) {
    let (app, shared, audio) = (ctx.app.clone(), ctx.shared.clone(), ctx.audio.clone());
    let started = shared.recording.load(Ordering::SeqCst);
    tauri::async_runtime::spawn(async move {
        let selection = tokio::task::spawn_blocking(paste::read_selection).await.ok().flatten();
        let ctx = Ctx { app, shared, audio };
        // A dictation that began meanwhile owns the pill.
        let quiet = ctx.shared.recording.load(Ordering::SeqCst) != started;
        let Some(raw) = selection else {
            if !quiet {
                ctx.fail("Select a word first", 1600);
            }
            return;
        };
        let term = raw
            .trim()
            .trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '(' | ')'))
            .to_string();
        if term.is_empty() || term.contains('\n') || term.chars().count() > 60 || term.split_whitespace().count() > 5 {
            if !quiet {
                ctx.fail("Select a short word or name", 1800);
            }
            return;
        }
        let added = ctx.shared.dict.add_term(&term);
        if matches!(added, Ok(true)) {
            ctx.shared.invalidate_warm();
        }
        // Checked again: the write takes a moment, and a dictation may have begun.
        if quiet || ctx.shared.recording.load(Ordering::SeqCst) != started {
            return;
        }
        match added {
            Ok(true) => ctx.ok(format!("Added “{}”", short_term(&term)), 1600),
            Ok(false) => ctx.flash("Already in your dictionary", 1600),
            Err(_) => ctx.fail("Couldn't save the word. Try again", 2500),
        }
    });
}

/// The newest transcript in the history log, so a paste that landed nowhere can be redone.
pub fn last_dictation() -> Option<String> {
    let log = std::fs::read_to_string(settings::data_dir().join("history.jsonl")).ok()?;
    log.lines().rev().find_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        let text = entry.get("text")?.as_str()?;
        (!text.trim().is_empty()).then(|| text.to_string())
    })
}

fn log_history(app: &str, spoken: Duration, transcribed_ms: u128, total_ms: u128, text: &str) {
    let path = settings::data_dir().join("history.jsonl");
    let Ok(mut file) = OpenOptions::new().append(true).create(true).open(path) else { return };
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = json!({
        "ts": ts,
        "app": app,
        "audio_ms": spoken.as_millis(),
        "release_to_text_ms": transcribed_ms,
        "release_to_paste_ms": total_ms,
        "text": text,
    });
    let _ = writeln!(file, "{line}");
}

pub fn log_mic_reopened(cause: &str) {
    log_error(&anyhow::anyhow!("microphone stopped mid-dictation and was reopened: {cause}"), Duration::ZERO, None);
}

fn log_error(e: &anyhow::Error, spoken: Duration, warm_age: Option<Duration>) {
    let path = settings::data_dir().join("errors.jsonl");
    let Ok(mut file) = OpenOptions::new().append(true).create(true).open(path) else { return };
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = json!({
        "ts": ts,
        "error": format!("{e:#}"),
        "audio_ms": spoken.as_millis(),
        "reused_connection_age_ms": warm_age.map(|d| d.as_millis()),
    });
    let _ = writeln!(file, "{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problem_fix_and_clear_match_area() {
        let dir = std::env::temp_dir().join(format!("dictate-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dict = dictionary::Store::new(dir.join("dictionary.txt"));
        let s = Shared::new(Settings::default(), dict, None);

        s.set_problem(ProblemArea::Mic, "Windows is blocking the microphone.");
        assert_eq!(s.problem().unwrap().fix, Some(ProblemFix::Privacy));

        s.set_problem(ProblemArea::Mic, "No sound came from this microphone.");
        assert_eq!(s.problem().unwrap().fix, Some(ProblemFix::Sound));

        s.clear_problem(ProblemArea::Key);
        assert!(s.problem().is_some());

        s.clear_problem(ProblemArea::Mic);
        assert!(s.problem().is_none());

        s.set_problem(ProblemArea::Key, "Rejected");
        assert_eq!(s.problem().unwrap().fix, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retryable_skips_auth_and_api_errors() {
        assert!(!retryable(&anyhow::anyhow!("Gemini rejected the API key")));
        assert!(!retryable(&anyhow::anyhow!("Gemini error: invalid")));
        assert!(retryable(&anyhow::anyhow!("Gemini closed the connection")));
    }

    #[test]
    fn short_term_caps_unicode_length() {
        assert_eq!(short_term("short"), "short");
        let long = "a".repeat(50);
        let capped = short_term(&long);
        assert_eq!(capped.chars().count(), 40);
        assert!(capped.ends_with('…'));
    }

    #[test]
    fn friendly_audio_classifies_causes() {
        let (_, denied) = friendly_audio("Access is denied (0x80070005)");
        assert!(denied.contains("blocking"));
        let (_, missing) = friendly_audio("No microphone found");
        assert!(missing.contains("Plug one in"));
    }

    #[test]
    fn failure_flash_fits_pill() {
        for err in [
            "Gemini took too long to answer",
            "Gemini rate limited the request",
            "Gemini closed the connection",
            "dns lookup failed",
            "something unexpected",
        ] {
            for saved in [false, true] {
                for partial in [false, true] {
                    let msg = failure_flash(&anyhow::anyhow!("{err}"), saved, partial);
                    assert!(msg.chars().count() <= 36, "too long ({}): {msg}", msg.chars().count());
                }
            }
        }
    }
}
