//! Two very quiet ticks, synthesised once and played from memory.

use std::sync::OnceLock;

use windows::{
    core::PCWSTR,
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
};

const RATE: u32 = 44_100;

fn tick(freq: f32, ms: u32, volume: f32) -> Vec<u8> {
    let n = RATE * ms / 1000;
    let mut pcm = Vec::with_capacity(n as usize * 2);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let attack = (i as f32 / (RATE as f32 * 0.002)).min(1.0);
        let decay = (-t * 90.0).exp();
        let s = (2.0 * std::f32::consts::PI * freq * t).sin() * attack * decay * volume;
        pcm.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
    }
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

static START: OnceLock<Vec<u8>> = OnceLock::new();
static STOP: OnceLock<Vec<u8>> = OnceLock::new();

fn play(buf: &'static [u8]) {
    unsafe {
        let _ = PlaySoundW(PCWSTR(buf.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

pub fn start() {
    play(START.get_or_init(|| tick(1320.0, 45, 0.10)));
}

pub fn stop() {
    play(STOP.get_or_init(|| tick(880.0, 45, 0.10)));
}
