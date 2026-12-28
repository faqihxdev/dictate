//! Keeps dictionary.txt the same on every machine. Dictation only ever reads the
//! local file; this thread merges it with the sync Worker in the background.
//!
//! Each line is an entry with the time it was last added or removed. The Worker
//! keeps the newest edit of each line, so removals spread too. sync-state.json
//! holds the last merged entries, which is how a missing line reads as a removal.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::{controller::Shared, dictionary::Store, settings};

const POLL: Duration = Duration::from_secs(2);
const PULL_EVERY: Duration = Duration::from_secs(60);
const RETRY_AFTER: Duration = Duration::from_secs(30);
const MAX_LINE: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    text: String,
    ts: u64,
    deleted: bool,
}

#[derive(Deserialize)]
struct Config {
    url: String,
    token: String,
}

#[derive(Serialize, Deserialize)]
struct Entries {
    entries: Vec<Entry>,
}

#[derive(Clone, Copy)]
enum Status {
    Off,
    Synced(SystemTime),
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SyncStatus {
    pub active: bool,
    pub label: String,
}

static STATUS: Mutex<Status> = Mutex::new(Status::Off);

/// Structured status for the Settings window.
pub fn status() -> SyncStatus {
    match *STATUS.lock().unwrap() {
        Status::Off => SyncStatus { active: false, label: "Only on this device".into() },
        Status::Failed => SyncStatus { active: true, label: "Sync paused. Retrying".into() },
        Status::Synced(at) => {
            let mins = at.elapsed().map(|d| d.as_secs() / 60).unwrap_or(0);
            let label = match mins {
                0 => "Synced just now".into(),
                1 => "Synced 1 min ago".into(),
                m => format!("Synced {m} min ago"),
            };
            SyncStatus { active: true, label }
        }
    }
}

/// Validates and stores the sync settings from `--import-sync <file>`.
pub fn import(json: &str) -> Result<()> {
    let config: Config = serde_json::from_str(json)?;
    if !config.url.starts_with("https://") || config.token.len() < 32 {
        bail!("sync settings need an https URL and a token");
    }
    settings::secret::write(settings::secret::SYNC, json.trim())?;
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The lines that sync: terms and replacements, without comments or blanks.
fn lines(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && l.chars().count() <= MAX_LINE)
        .filter(|l| seen.insert(l.to_string()))
        .map(String::from)
        .collect()
}

/// Records lines added or removed since the last merge.
fn note_local_edits(state: &mut BTreeMap<String, Entry>, local: &[String], now: u64) {
    let present: HashSet<&str> = local.iter().map(String::as_str).collect();
    for line in local {
        if state.get(line).is_none_or(|e| e.deleted) {
            state.insert(line.clone(), Entry { text: line.clone(), ts: now, deleted: false });
        }
    }
    for entry in state.values_mut() {
        if !entry.deleted && !present.contains(entry.text.as_str()) {
            entry.deleted = true;
            entry.ts = now;
        }
    }
}

/// Applies the merged entries to the file: drops lines removed elsewhere, keeps
/// the user's order and comments, and appends new lines oldest first.
fn apply(text: &str, merged: &BTreeMap<String, Entry>) -> Option<String> {
    let removed = |line: &str| merged.get(line).is_some_and(|e| e.deleted);
    let kept: Vec<&str> = text.lines().filter(|l| !removed(l.trim())).collect();
    let present: HashSet<&str> = kept.iter().map(|l| l.trim()).collect();
    let mut added: Vec<&Entry> = merged.values().filter(|e| !e.deleted && !present.contains(e.text.as_str())).collect();
    added.sort_by_key(|e| e.ts);
    if added.is_empty() && kept.len() == text.lines().count() {
        return None;
    }
    let mut out = kept.join("\n");
    for entry in added {
        out.push('\n');
        out.push_str(&entry.text);
    }
    out.push('\n');
    Some(out)
}

fn state_path() -> std::path::PathBuf {
    settings::data_dir().join("sync-state.json")
}

fn load_state() -> BTreeMap<String, Entry> {
    fs::read_to_string(state_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Entries>(&s).ok())
        .map(|e| e.entries.into_iter().map(|e| (e.text.clone(), e)).collect())
        .unwrap_or_default()
}

fn save_state(state: &BTreeMap<String, Entry>) -> std::io::Result<()> {
    let entries = Entries { entries: state.values().cloned().collect() };
    let tmp = state_path().with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec(&entries)?)?;
    fs::rename(tmp, state_path())
}

/// Returns true when the dictionary file changed.
fn sync_once(agent: &ureq::Agent, config: &Config, store: &Store) -> Result<bool> {
    let local = lines(&fs::read_to_string(store.path()).unwrap_or_default());
    let mut state = load_state();
    note_local_edits(&mut state, &local, now_ms());
    save_state(&state)?;

    let body = Entries { entries: state.into_values().collect() };
    let merged: Entries = agent
        .post(&config.url)
        .header("authorization", &format!("Bearer {}", config.token))
        .send_json(&body)?
        .body_mut()
        .read_json()?;
    let merged: BTreeMap<String, Entry> = merged.entries.into_iter().map(|e| (e.text.clone(), e)).collect();
    save_state(&merged)?;
    Ok(store.rewrite(|text| apply(text, &merged))?)
}

pub fn start(shared: Arc<Shared>) {
    if settings::test_run() {
        return;
    }
    thread::Builder::new()
        .name("sync".into())
        .spawn(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(15)))
                .build()
                .into();
            let store = &shared.dict;
            let mut seen = None;
            let mut next_pull = Instant::now();
            loop {
                let modified = store.modified();
                let edited = modified != seen;
                if edited {
                    seen = modified;
                    shared.invalidate_warm();
                }
                if edited || Instant::now() >= next_pull {
                    let config = settings::secret::read(settings::secret::SYNC)
                        .and_then(|json| serde_json::from_str::<Config>(&json).ok());
                    next_pull = Instant::now() + PULL_EVERY;
                    if let Some(config) = config {
                        let status = match sync_once(&agent, &config, store) {
                            Ok(changed) => {
                                if changed {
                                    seen = store.modified();
                                    shared.invalidate_warm();
                                }
                                Status::Synced(SystemTime::now())
                            }
                            Err(e) => {
                                log::warn!("dictionary sync failed: {e}");
                                next_pull = Instant::now() + RETRY_AFTER;
                                Status::Failed
                            }
                        };
                        *STATUS.lock().unwrap() = status;
                    }
                }
                thread::sleep(POLL);
            }
        })
        .expect("spawn sync thread");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, ts: u64, deleted: bool) -> (String, Entry) {
        (text.into(), Entry { text: text.into(), ts, deleted })
    }

    #[test]
    fn notes_additions_and_removals() {
        let mut state: BTreeMap<_, _> = [entry("Kept", 1, false), entry("Gone", 1, false), entry("Back", 1, true)].into();
        note_local_edits(&mut state, &["Kept".into(), "Back".into(), "New".into()], 9);
        assert_eq!(state["Kept"], Entry { text: "Kept".into(), ts: 1, deleted: false });
        assert_eq!(state["Gone"], Entry { text: "Gone".into(), ts: 9, deleted: true });
        assert_eq!(state["Back"], Entry { text: "Back".into(), ts: 9, deleted: false });
        assert_eq!(state["New"], Entry { text: "New".into(), ts: 9, deleted: false });
    }

    #[test]
    fn applies_merge_keeping_order_and_comments() {
        let merged: BTreeMap<_, _> =
            [entry("A", 1, false), entry("B", 1, true), entry("Late", 5, false), entry("Early", 3, false)].into();
        let text = "# header\n\nA\nB\nlocal only\n";
        assert_eq!(apply(text, &merged).unwrap(), "# header\n\nA\nlocal only\nEarly\nLate\n");
        assert_eq!(apply("A\n", &[entry("A", 1, false)].into()), None);
    }

    #[test]
    fn skips_comments_blanks_and_duplicates() {
        assert_eq!(lines("# c\n\n Foo \nFoo\nbtw -> by the way\n"), vec!["Foo", "btw -> by the way"]);
    }
}
