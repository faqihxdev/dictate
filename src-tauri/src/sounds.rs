//! Very quiet ticks, synthesised once and played from memory: a high one on
//! start (twice for hands-free), a lower one on stop, a soft low one on cancel,
//! a soft even pair before hands-free's time limit, and a falling pair when
//! something fails.

use std::sync::OnceLock;

const RATE: u32 = 44_100;

fn tone(pcm: &mut Vec<u8>, freq: f32, ms: u32, volume: f32) {
    let n = RATE * ms / 1000;
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let attack = (i as f32 / (RATE as f32 * 0.002)).min(1.0);
        let decay = (-t * 90.0).exp();
        let s = (2.0 * std::f32::consts::PI * freq * t).sin() * attack * decay * volume;
        pcm.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
    }
}

fn tick(freq: f32, ms: u32, volume: f32) -> Vec<u8> {
    let mut pcm = Vec::new();
    tone(&mut pcm, freq, ms, volume);
    wav(pcm)
}

fn wav(pcm: Vec<u8>) -> Vec<u8> {
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

#[cfg(windows)]
mod platform {
    use windows::{
        core::PCWSTR,
        Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    };

    pub struct Sound(Vec<u8>);

    impl Sound {
        pub fn new(wav: Vec<u8>) -> Self {
            Sound(wav)
        }

        pub fn play(&self) {
            unsafe {
                let _ = PlaySoundW(PCWSTR(self.0.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::{rc::Retained, AnyThread};
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSData;

    pub struct Sound(Retained<NSSound>);

    // NSSound plays on its own thread; Dictate only calls stop and play on it.
    unsafe impl Send for Sound {}
    unsafe impl Sync for Sound {}

    impl Sound {
        pub fn new(wav: Vec<u8>) -> Self {
            let data = NSData::with_bytes(&wav);
            let sound = NSSound::initWithData(NSSound::alloc(), &data).expect("valid WAV");
            Sound(sound)
        }

        pub fn play(&self) {
            self.0.stop();
            self.0.play();
        }
    }
}

static START: OnceLock<platform::Sound> = OnceLock::new();
static STOP: OnceLock<platform::Sound> = OnceLock::new();
static ERROR: OnceLock<platform::Sound> = OnceLock::new();

static CANCEL: OnceLock<platform::Sound> = OnceLock::new();
static WARN: OnceLock<platform::Sound> = OnceLock::new();

/// Two soft equal ticks: hands-free is about to reach its limit.
pub fn warn() {
    WARN.get_or_init(|| {
        let mut pcm = Vec::new();
        tone(&mut pcm, 990.0, 35, 0.07);
        tone(&mut pcm, 0.0, 70, 0.0);
        tone(&mut pcm, 990.0, 35, 0.07);
        platform::Sound::new(wav(pcm))
    })
    .play();
}

/// A soft, low tick when a dictation is thrown away.
pub fn cancel() {
    CANCEL.get_or_init(|| platform::Sound::new(tick(587.0, 40, 0.07))).play();
}

pub fn error() {
    ERROR
        .get_or_init(|| {
            let mut pcm = Vec::new();
            tone(&mut pcm, 660.0, 45, 0.10);
            tone(&mut pcm, 0.0, 40, 0.0);
            tone(&mut pcm, 495.0, 60, 0.10);
            platform::Sound::new(wav(pcm))
        })
        .play();
}

pub fn start() {
    START.get_or_init(|| platform::Sound::new(tick(1320.0, 45, 0.10))).play();
}

pub fn stop() {
    STOP.get_or_init(|| platform::Sound::new(tick(880.0, 45, 0.10))).play();
}
