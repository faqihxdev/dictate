//! Saved audio for failed dictations, so a bad connection or timeout never
//! loses spoken words. Each recording is a standard 16 kHz mono 16-bit WAV in
//! `<data_dir>/failed/`, kept until a retry succeeds or the user discards it.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Result};
use serde::Serialize;

use crate::{audio::RATE, settings};

const MAX_SAVED: usize = 10;
const WAV_HEADER_LEN: usize = 44;
const BYTES_PER_SEC: u64 = RATE as u64 * 2;
const PREFIX: &str = "dictation-";
const SUFFIX: &str = ".wav";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FailedRecording {
    pub id: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub ts_ms: u64,
    pub duration_ms: u32,
}

pub fn dir() -> PathBuf {
    let path = settings::data_dir().join("failed");
    let _ = ensure_dir(&path);
    path
}

fn ensure_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).recursive(true).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path)
    }
}

/// Encodes 16 kHz mono little-endian i16 PCM into a standard WAV container.
pub fn encode_wav(samples: &[i16]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2).min(u32::MAX as usize - 36) as u32;
    let mut out = Vec::with_capacity(WAV_HEADER_LEN + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in &samples[..(data_bytes as usize / 2)] {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

pub fn duration_ms_of_wav(wav: &[u8]) -> u32 {
    duration_ms_of_file_len(wav.len() as u64)
}

fn duration_ms_of_file_len(len: u64) -> u32 {
    let pcm_bytes = len.saturating_sub(WAV_HEADER_LEN as u64);
    ((pcm_bytes * 1000) / BYTES_PER_SEC).min(u32::MAX as u64) as u32
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

fn parse_filename(name: &str) -> Option<(String, u64)> {
    let stem = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    if !is_valid_id(stem) {
        return None;
    }
    let ts_ms = stem.parse::<u64>().ok()?;
    Some((stem.to_string(), ts_ms))
}

fn file_path(dir: &Path, id: &str) -> Result<PathBuf> {
    if !is_valid_id(id) {
        bail!("Invalid recording id");
    }
    Ok(dir.join(format!("{PREFIX}{id}{SUFFIX}")))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

pub fn save(samples: &[i16]) -> Result<FailedRecording> {
    save_in(&dir(), samples, now_ms())
}

pub fn list() -> Vec<FailedRecording> {
    list_in(&dir())
}

pub fn load_wav(id: &str) -> Result<Vec<u8>> {
    load_wav_in(&dir(), id)
}

pub fn delete(id: &str) -> Result<()> {
    delete_in(&dir(), id)
}

fn save_in(dir: &Path, samples: &[i16], mut ts_ms: u64) -> Result<FailedRecording> {
    if samples.is_empty() {
        bail!("Empty recording");
    }
    ensure_dir(dir)?;
    let mut id = ts_ms.to_string();
    while dir.join(format!("{PREFIX}{id}{SUFFIX}")).exists() {
        ts_ms = ts_ms.saturating_add(1);
        id = ts_ms.to_string();
    }
    let wav = encode_wav(samples);
    let final_path = dir.join(format!("{PREFIX}{id}{SUFFIX}"));
    let tmp_path = dir.join(format!("{PREFIX}{id}{SUFFIX}.tmp"));
    fs::write(&tmp_path, &wav)?;
    if let Err(e) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e.into());
    }
    prune_in(dir, MAX_SAVED);
    Ok(FailedRecording { id, ts_ms, duration_ms: duration_ms_of_wav(&wav) })
}

fn list_in(dir: &Path) -> Vec<FailedRecording> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut items: Vec<FailedRecording> = entries
        .filter_map(std::result::Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let (id, ts_ms) = parse_filename(name.to_str()?)?;
            let meta = entry.metadata().ok()?;
            if !meta.is_file() || meta.len() <= WAV_HEADER_LEN as u64 {
                return None;
            }
            Some(FailedRecording { id, ts_ms, duration_ms: duration_ms_of_file_len(meta.len()) })
        })
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.ts_ms));
    items
}

fn load_wav_in(dir: &Path, id: &str) -> Result<Vec<u8>> {
    let path = file_path(dir, id)?;
    Ok(fs::read(path)?)
}

fn delete_in(dir: &Path, id: &str) -> Result<()> {
    let path = file_path(dir, id)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn prune_in(dir: &Path, keep: usize) {
    let items = list_in(dir);
    for old in items.into_iter().skip(keep) {
        let _ = delete_in(dir, &old.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dictate-rec-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn encode_wav_writes_valid_16k_mono_pcm() {
        let samples = vec![0i16, 1000, -1000, i16::MAX, i16::MIN];
        let wav = encode_wav(&samples);
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 10);
        assert_eq!(i16::from_le_bytes(wav[46..48].try_into().unwrap()), 1000);
        assert_eq!(i16::from_le_bytes(wav[48..50].try_into().unwrap()), -1000);
    }

    #[test]
    fn save_list_load_delete_roundtrip() {
        let dir = temp_dir("roundtrip");
        let one_sec = vec![123i16; 16_000];
        let a = save_in(&dir, &one_sec, 1_700_000_000_000).unwrap();
        let b = save_in(&dir, &vec![456i16; 32_000], 1_700_000_005_000).unwrap();
        assert_eq!(a.duration_ms, 1000);
        assert_eq!(b.duration_ms, 2000);

        let listed = list_in(&dir);
        assert_eq!(listed, vec![b.clone(), a.clone()]);

        let loaded = load_wav_in(&dir, &a.id).unwrap();
        assert_eq!(loaded.len(), 44 + 32_000);

        delete_in(&dir, &a.id).unwrap();
        assert_eq!(list_in(&dir), vec![b]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_keeps_newest_entries() {
        let dir = temp_dir("prune");
        let clip = vec![1i16; 1600];
        for i in 0..(MAX_SAVED + 3) {
            save_in(&dir, &clip, 1_700_000_000_000 + i as u64 * 1000).unwrap();
        }
        let listed = list_in(&dir);
        assert_eq!(listed.len(), MAX_SAVED);
        assert_eq!(listed.first().unwrap().ts_ms, 1_700_000_000_000 + (MAX_SAVED + 2) as u64 * 1000);
        assert_eq!(listed.last().unwrap().ts_ms, 1_700_000_000_000 + 3_000);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_and_traversal_ids() {
        let dir = temp_dir("invalid");
        assert!(load_wav_in(&dir, "../settings.json").is_err());
        assert!(load_wav_in(&dir, "").is_err());
        assert!(load_wav_in(&dir, "abc").is_err());
        assert!(delete_in(&dir, "../history.jsonl").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
