//! Microphone capture on a dedicated thread.
//!
//! The stream opens on the first `start` and stays open for a short while after
//! `stop`, so quick follow-up dictations start instantly and keep a 300 ms
//! pre-roll. Audio is converted to 16 kHz mono i16, the format Gemini Live expects.

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    ErrorKind, Sample, SampleFormat,
};
use serde::Serialize;
use tokio::sync::mpsc::UnboundedSender;

pub const RATE: u32 = 16_000;
const PREROLL: usize = (RATE as usize * 3) / 10;
const KEEP_OPEN: Duration = Duration::from_secs(30);
/// How often a dictation checks that its stream is still alive.
const WATCH: Duration = Duration::from_millis(100);
/// Reopens allowed in one dictation before it gives up on the microphone.
const MAX_REOPENS: u32 = 3;

type Sink = Arc<Mutex<Option<UnboundedSender<Vec<i16>>>>>;
/// Why the stream died, once it has.
type Died = Arc<Mutex<Option<String>>>;

pub enum Issue {
    /// The microphone couldn't be opened or stopped mid-dictation.
    Lost(String),
    /// The stream died mid-dictation and was reopened; the cause, for the log.
    Reopened(String),
}

enum Cmd {
    Start(UnboundedSender<Vec<i16>>),
    Stop,
    UseDevice(Option<String>),
}

pub struct Audio {
    cmd: mpsc::Sender<Cmd>,
    level: Arc<AtomicU32>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Microphone {
    pub id: String,
    pub name: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Microphones {
    pub default: Option<String>,
    pub devices: Vec<Microphone>,
}

/// Input devices by display name, with the id `UseDevice` takes.
pub fn microphones() -> Microphones {
    let host = cpal::default_host();
    let name = |d: &cpal::Device| d.description().ok().map(|desc| desc.name().to_string());
    let devices = host
        .input_devices()
        .map(|devices| {
            devices
                .filter_map(|d| Some(Microphone { id: d.id().ok()?.to_string(), name: name(&d)? }))
                .collect()
        })
        .unwrap_or_default();
    Microphones { default: host.default_input_device().as_ref().and_then(name), devices }
}

impl Audio {
    /// `device` is a microphone id from `microphones()`; None follows the system default.
    pub fn spawn(device: Option<String>, on_issue: impl Fn(Issue) + Send + 'static) -> Self {
        let (cmd, rx) = mpsc::channel();
        let level = Arc::new(AtomicU32::new(0));
        let level_thread = level.clone();
        thread::Builder::new()
            .name("audio".into())
            .spawn(move || run(rx, device, level_thread, on_issue))
            .expect("spawn audio thread");
        Audio { cmd, level }
    }

    pub fn start(&self, tx: UnboundedSender<Vec<i16>>) {
        // A stream that died while idle leaves its last level behind, which would
        // count as heard sound until the audio thread gets to the new start.
        self.level.store(0, Ordering::Relaxed);
        let _ = self.cmd.send(Cmd::Start(tx));
    }

    pub fn stop(&self) {
        let _ = self.cmd.send(Cmd::Stop);
    }

    /// Takes effect from the next dictation.
    pub fn use_device(&self, device: Option<String>) {
        let _ = self.cmd.send(Cmd::UseDevice(device));
    }

    /// RMS of the last ~33 ms of input, 0.0 to 1.0.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

fn run(rx: mpsc::Receiver<Cmd>, mut device: Option<String>, level: Arc<AtomicU32>, on_issue: impl Fn(Issue)) {
    let sink: Sink = Arc::new(Mutex::new(None));
    let mut stream: Option<(cpal::Stream, Died)> = None;
    let mut stale = false;
    let mut opened_default: Option<String> = None;
    let mut last_stop = Instant::now();
    let mut reopens = 0;
    loop {
        let watch = if sink.lock().unwrap().is_some() { WATCH } else { Duration::from_secs(1) };
        match rx.recv_timeout(watch) {
            Ok(Cmd::UseDevice(id)) => {
                device = id;
                stale = true;
                if sink.lock().unwrap().is_none() {
                    stream = None;
                    level.store(0, Ordering::Relaxed);
                }
            }
            Ok(Cmd::Start(tx)) => {
                reopens = 0;
                let healthy = stream.as_ref().is_some_and(|(_, died)| died.lock().unwrap().is_none());
                // Following the system default: reopen if the user changed it since.
                let default_now = device.is_none().then(default_id).flatten();
                if device.is_none() && default_now != opened_default {
                    stale = true;
                }
                let reopen = !healthy || stale;
                if reopen {
                    // Dropped before the sink is set, so the old microphone's pre-roll stays out.
                    stream = None;
                    stale = false;
                    opened_default = default_now;
                    level.store(0, Ordering::Relaxed);
                }
                *sink.lock().unwrap() = Some(tx);
                if reopen {
                    match open(device.as_deref(), sink.clone(), level.clone()) {
                        Ok(s) => stream = Some(s),
                        Err(e) => {
                            *sink.lock().unwrap() = None;
                            on_issue(Issue::Lost(e.to_string()));
                        }
                    }
                }
            }
            Ok(Cmd::Stop) => {
                *sink.lock().unwrap() = None;
                last_stop = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let idle = sink.lock().unwrap().is_none();
                let died = stream.as_ref().and_then(|(_, died)| died.lock().unwrap().clone());
                if let (Some(cause), false) = (died, idle) {
                    stream = None;
                    level.store(0, Ordering::Relaxed);
                    // Windows invalidates a stream when it resets the device, as it does
                    // when the device's driver or format changes. The device is usually
                    // back at once, so the dictation carries on with a moment missing.
                    let reopened = if reopens < MAX_REOPENS {
                        reopens += 1;
                        open(device.as_deref(), sink.clone(), level.clone())
                    } else {
                        Err(anyhow::anyhow!("it kept stopping"))
                    };
                    match reopened {
                        Ok(s) => {
                            stream = Some(s);
                            stale = false;
                            opened_default = device.is_none().then(default_id).flatten();
                            on_issue(Issue::Reopened(cause));
                        }
                        Err(e) => {
                            *sink.lock().unwrap() = None;
                            on_issue(Issue::Lost(format!("The microphone is no longer available ({cause}; reopening: {e})")));
                        }
                    }
                    continue;
                }
                if idle && stream.is_some() && last_stop.elapsed() > KEEP_OPEN {
                    stream = None;
                    level.store(0, Ordering::Relaxed);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn default_id() -> Option<String> {
    cpal::default_host().default_input_device()?.id().ok().map(|id| id.to_string())
}

/// Opens the chosen microphone, or the system default when it is unset or unplugged.
fn open(id: Option<&str>, sink: Sink, level: Arc<AtomicU32>) -> anyhow::Result<(cpal::Stream, Died)> {
    let host = cpal::default_host();
    if let Some(device) = id.and_then(|id| id.parse::<cpal::DeviceId>().ok()).and_then(|id| host.device_by_id(&id)) {
        return open_device(&device, sink, level);
    }
    let default = host.default_input_device().ok_or_else(|| anyhow::anyhow!("No microphone found"))?;
    // On Windows, cpal opens the default through a virtual device. Its activation has
    // failed with RPC_E_CHANGED_MODE on every press until Dictate restarted, so the
    // microphone is opened by its id. `run` already reopens when the default changes.
    match default.id().ok().and_then(|id| host.device_by_id(&id)) {
        // On failure, keep the first error: it names the real cause, such as privacy settings.
        Some(device) => open_device(&device, sink.clone(), level.clone())
            .or_else(|first| open_device(&default, sink, level).map_err(|_| first)),
        None => open_device(&default, sink, level),
    }
}

fn open_device(device: &cpal::Device, sink: Sink, level: Arc<AtomicU32>) -> anyhow::Result<(cpal::Stream, Died)> {
    let config = device.default_input_config()?;
    let died: Died = Arc::new(Mutex::new(None));
    let died_cb = died.clone();
    let err = move |e: cpal::Error| {
        // cpal reports these and keeps the stream running. A USB microphone that
        // stutters raises Xrun.
        if matches!(e.kind(), ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied) {
            return;
        }
        died_cb.lock().unwrap().get_or_insert_with(|| e.to_string());
    };
    let mut proc = Processor::new(config.sample_rate() as f64, config.channels() as usize, sink, level);

    let stream = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            config.into(),
            move |d: &[f32], _: &_| proc.push(d.iter().copied()),
            err,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            config.into(),
            move |d: &[i16], _: &_| proc.push(d.iter().map(|&s| s.to_sample::<f32>())),
            err,
            None,
        )?,
        SampleFormat::I32 => device.build_input_stream(
            config.into(),
            move |d: &[i32], _: &_| proc.push(d.iter().map(|&s| s.to_sample::<f32>())),
            err,
            None,
        )?,
        SampleFormat::U16 => device.build_input_stream(
            config.into(),
            move |d: &[u16], _: &_| proc.push(d.iter().map(|&s| s.to_sample::<f32>())),
            err,
            None,
        )?,
        other => anyhow::bail!("Unsupported microphone format {other}"),
    };
    stream.play()?;
    Ok((stream, died))
}

/// Downmix, low-pass, resample to 16 kHz and hand samples to whoever is listening.
struct Processor {
    channels: usize,
    frame_sum: f32,
    frame_n: usize,
    step: f64,
    pos: f64,
    last: f32,
    alpha: f32,
    lp1: f32,
    lp2: f32,
    out: Vec<i16>,
    preroll: VecDeque<i16>,
    sink: Sink,
    level: Arc<AtomicU32>,
    energy: f64,
    energy_n: usize,
}

impl Processor {
    fn new(rate: f64, channels: usize, sink: Sink, level: Arc<AtomicU32>) -> Self {
        let cutoff = 7_000.0_f64.min(rate * 0.45);
        Processor {
            channels: channels.max(1),
            frame_sum: 0.0,
            frame_n: 0,
            step: rate / RATE as f64,
            pos: 0.0,
            last: 0.0,
            alpha: (1.0 - (-2.0 * std::f64::consts::PI * cutoff / rate).exp()) as f32,
            lp1: 0.0,
            lp2: 0.0,
            out: Vec::with_capacity(2048),
            preroll: VecDeque::with_capacity(PREROLL),
            sink,
            level,
            energy: 0.0,
            energy_n: 0,
        }
    }

    fn push(&mut self, data: impl Iterator<Item = f32>) {
        for s in data {
            self.frame_sum += s;
            self.frame_n += 1;
            if self.frame_n == self.channels {
                let mono = self.frame_sum / self.channels as f32;
                self.frame_sum = 0.0;
                self.frame_n = 0;
                self.resample(mono);
            }
        }
        if self.out.is_empty() {
            return;
        }

        for &s in &self.out {
            let v = s as f64 / 32768.0;
            self.energy += v * v;
        }
        self.energy_n += self.out.len();
        if self.energy_n >= RATE as usize / 30 {
            let rms = (self.energy / self.energy_n as f64).sqrt() as f32;
            self.level.store(rms.to_bits(), Ordering::Relaxed);
            self.energy = 0.0;
            self.energy_n = 0;
        }

        let guard = self.sink.try_lock();
        match guard.as_ref().ok().and_then(|g| g.as_ref()) {
            Some(tx) => {
                if !self.preroll.is_empty() {
                    let _ = tx.send(self.preroll.drain(..).collect());
                }
                let _ = tx.send(std::mem::replace(&mut self.out, Vec::with_capacity(2048)));
            }
            None => {
                self.preroll.extend(self.out.drain(..));
                let excess = self.preroll.len().saturating_sub(PREROLL);
                self.preroll.drain(..excess);
            }
        }
    }

    fn resample(&mut self, x: f32) {
        let y = if self.step > 1.0 {
            self.lp1 += self.alpha * (x - self.lp1);
            self.lp2 += self.alpha * (self.lp1 - self.lp2);
            self.lp2
        } else {
            x
        };
        while self.pos < 1.0 {
            let v = self.last + (y - self.last) * self.pos as f32;
            self.out.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.pos += self.step;
        }
        self.pos -= 1.0;
        self.last = y;
    }
}
