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
    dictionary,
    hotkey::{self, Key},
    overlay::{self, View},
    paste, settings,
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
const HANDS_FREE_MAX: Duration = Duration::from_secs(9 * 60 + 50);
/// Gemini closes idle sessions after about 60 s.
const WARM_TTL: Duration = Duration::from_secs(45);
/// Below this RMS (-60 dBFS) the whole time, the microphone sent silence.
const SILENT: f32 = 0.001;

pub enum Event {
    Key(Key),
    Stop,
    Cancel,
    AudioError(String),
    Timer,
}

pub struct Shared {
    pub settings: RwLock<Settings>,
    pub dict: dictionary::Store,
    pub key: RwLock<Option<String>>,
    warm: Mutex<Option<(Instant, stt::Ws)>>,
    overlay_gen: AtomicU64,
}

impl Shared {
    pub fn new(settings: Settings, dict: dictionary::Store, key: Option<String>) -> Self {
        Shared {
            settings: RwLock::new(settings),
            dict,
            key: RwLock::new(key),
            warm: Mutex::new(None),
            overlay_gen: AtomicU64::new(0),
        }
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
    session: JoinHandle<anyhow::Result<Option<String>>>,
    levels: JoinHandle<()>,
    started: Instant,
    warm_age: Option<Duration>,
    /// Loudest level seen, as f32 bits.
    peak: Arc<AtomicU32>,
}

struct Ctx {
    app: AppHandle,
    shared: Arc<Shared>,
    audio: Arc<Audio>,
}

impl Ctx {
    fn show(&self, state: &'static str, text: Option<String>) -> u64 {
        let generation = self.shared.overlay_gen.fetch_add(1, Ordering::SeqCst) + 1;
        overlay::show(&self.app, View { state, text });
        generation
    }

    fn flash(&self, text: impl Into<String>, ms: u64) {
        let generation = self.show("info", Some(text.into()));
        hide_later(self.app.clone(), self.shared.clone(), generation, ms);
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
                    ctx.show("handsfree", None);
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
            Event::Stop => {
                if let (Phase::HandsFree(_), Some(r)) = (&phase, rec.take()) {
                    finish(&ctx, r);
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
                    if let Some(r) = rec.take() {
                        finish(&ctx, r);
                    }
                    phase = Phase::Idle;
                }
                _ => {}
            },
            Event::Key(Key::Escape) | Event::Cancel => {
                if let Some(r) = rec.take() {
                    cancel(&ctx, r);
                }
                phase = Phase::Idle;
            }
            Event::AudioError(message) => {
                if let Some(r) = rec.take() {
                    cancel(&ctx, r);
                    phase = Phase::Idle;
                }
                ctx.flash(message, 2500);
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
        ctx.flash("Add your Gemini key in Settings", 2500);
        crate::show_settings(&ctx.app);
        return None;
    };
    if ctx.shared.settings.read().unwrap().sounds {
        sounds::start();
    }
    hotkey::ESC_ARMED.store(true, Ordering::Relaxed);
    ctx.show("listening", None);

    let (audio_tx, audio_rx) = unbounded_channel();
    ctx.audio.start(audio_tx);

    let warm = ctx.shared.warm.lock().unwrap().take().filter(|(at, _)| at.elapsed() < WARM_TTL);
    let warm_age = warm.as_ref().map(|(at, _)| at.elapsed());
    let smart = cfg.smart;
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
    hotkey::ESC_ARMED.store(false, Ordering::Relaxed);
    rec.levels.abort();
    // Gemini never ends a turn of pure silence, so catch a dead microphone here.
    if f32::from_bits(rec.peak.load(Ordering::Relaxed)) < SILENT {
        ctx.audio.stop();
        let _ = rec.ctrl.send(stt::Ctrl::Cancel);
        return ctx.flash("No sound from the mic · pick one in Settings", 3500);
    }
    let settings = ctx.shared.settings.read().unwrap().clone();
    if settings.sounds {
        sounds::stop();
    }
    ctx.show("finishing", None);
    let released = Instant::now();
    let spoken = rec.started.elapsed();
    let (app, shared, audio) = (ctx.app.clone(), ctx.shared.clone(), ctx.audio.clone());

    tauri::async_runtime::spawn(async move {
        sleep(TAIL).await;
        audio.stop();
        let _ = rec.ctrl.send(stt::Ctrl::Finish);
        let result = rec.session.await;
        let transcribed_ms = released.elapsed().as_millis();
        prewarm(shared.clone());

        let ctx = Ctx { app, shared, audio };
        let text = match result {
            Ok(Ok(Some(text))) if !text.is_empty() => text,
            Ok(Ok(Some(_))) => return ctx.flash("Didn't catch that", 1200),
            Ok(Ok(None)) => return,
            Ok(Err(e)) => {
                log_error(&e, spoken, rec.warm_age);
                return ctx.flash(friendly(&e), 3000);
            }
            Err(_) => return ctx.flash("Something went wrong", 2000),
        };
        let dict = ctx.shared.dict.current();
        let outcome = tokio::task::spawn_blocking(move || {
            let target = paste::foreground();
            let mut text = dict.apply(&text);
            if settings.single_line_terminals && target.is_terminal() {
                text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            let outcome = paste::paste(&text, &target);
            (target, text, outcome)
        })
        .await;

        let Ok((target, text, outcome)) = outcome else { return };
        let total_ms = released.elapsed().as_millis();
        let words = text.split_whitespace().count();
        match outcome {
            Ok(paste::Outcome::Pasted) => {
                let generation = ctx.show("done", Some(format!("{words} words")));
                hide_later(ctx.app.clone(), ctx.shared.clone(), generation, 700);
            }
            Ok(paste::Outcome::CopiedOnly) => ctx.flash("Copied · press Ctrl+V to paste", 2500),
            Err(_) => ctx.flash("Couldn't paste", 2000),
        }
        log_history(&target.app, spoken, transcribed_ms, total_ms, &text);
    });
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
        "Gemini rejected the API key".into()
    } else if text.contains("closed the connection") {
        "Gemini dropped the connection. Try again".into()
    } else if text.contains("dns") || text.contains("connect") || text.contains("os error") {
        "Can't reach Gemini. Check your connection".into()
    } else if text.contains("too long") {
        "Gemini took too long. Try again".into()
    } else {
        "Transcription failed. Try again".into()
    }
}

fn add_selection(ctx: &Ctx) {
    let (app, shared, audio) = (ctx.app.clone(), ctx.shared.clone(), ctx.audio.clone());
    tauri::async_runtime::spawn(async move {
        let selection = tokio::task::spawn_blocking(paste::read_selection).await.ok().flatten();
        let ctx = Ctx { app, shared, audio };
        let Some(raw) = selection else {
            return ctx.flash("Select a word first", 1400);
        };
        let term = raw
            .trim()
            .trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '(' | ')'))
            .to_string();
        if term.is_empty() || term.contains('\n') || term.chars().count() > 60 || term.split_whitespace().count() > 5 {
            return ctx.flash("Select a short word or name", 1600);
        }
        match ctx.shared.dict.add_term(&term) {
            Ok(true) => {
                ctx.shared.invalidate_warm();
                ctx.flash(format!("Added “{term}”"), 1400);
            }
            Ok(false) => ctx.flash(format!("“{term}” is already in your dictionary"), 1600),
            Err(_) => ctx.flash("Couldn't save the dictionary", 2000),
        }
    });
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
