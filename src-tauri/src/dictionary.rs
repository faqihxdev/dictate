//! Plain-text dictionary.txt in the app's data folder.
//! A line is either a term ("Growatt") sent to Gemini as custom vocabulary,
//! or a replacement ("btw -> by the way") applied after transcription.

use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::Mutex,
    time::SystemTime,
};

/// Gemini Transcribe accepts up to 1,000 terms but works best with about 100.
const MAX_VOCABULARY: usize = 100;

const SEED: &str = "\
# Dictate dictionary
# One word or phrase per line helps Gemini spell it right.
# Replacements: write  spoken -> written   (for example: btw -> by the way)
# Ctrl + Caps Lock adds the selected word to the end of this file.
# Newest words are sent first; Gemini uses up to 100.

Claude
Claude Code
Codex
Gemini
GitHub
TypeScript
PowerShell
Windows Terminal
VS Code
pnpm
MCP
AGENTS.md
CLAUDE.md
README.md

btw -> by the way
";

#[derive(Default, Clone)]
pub struct Dictionary {
    pub terms: Vec<String>,
    pub replacements: Vec<(String, String)>,
}

impl Dictionary {
    fn parse(text: &str) -> Self {
        let mut dict = Dictionary::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((from, to)) = line.split_once("->") {
                let (from, to) = (from.trim(), to.trim());
                if !from.is_empty() {
                    dict.replacements.push((from.to_string(), to.to_string()));
                }
            } else {
                dict.terms.push(line.to_string());
            }
        }
        dict
    }

    /// Newest terms first, so words added recently always make the cut.
    pub fn vocabulary(&self) -> Vec<String> {
        self.terms.iter().rev().take(MAX_VOCABULARY).cloned().collect()
    }

    pub fn apply(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (from, to) in &self.replacements {
            out = replace_phrase(&out, from, to);
        }
        out
    }
}

/// Case-insensitive whole-phrase replacement.
fn replace_phrase(text: &str, from: &str, to: &str) -> String {
    let lower = text.to_lowercase();
    let needle = from.to_lowercase();
    if needle.is_empty() || lower.len() != text.len() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find(&needle) {
        let start = i + pos;
        let end = start + needle.len();
        let before_ok = text[..start].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after_ok = text[end..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        out.push_str(&text[i..start]);
        if before_ok && after_ok {
            out.push_str(to);
        } else {
            out.push_str(&text[start..end]);
        }
        i = end;
    }
    out.push_str(&text[i..]);
    out
}

pub struct Store {
    path: PathBuf,
    cache: Mutex<(Option<SystemTime>, Dictionary)>,
    /// Held while Dictate itself writes the file.
    writing: Mutex<()>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        if !path.exists() {
            let _ = fs::write(&path, SEED);
        }
        Store {
            path,
            cache: Mutex::new((None, Dictionary::default())),
            writing: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    pub fn modified(&self) -> Option<SystemTime> {
        fs::metadata(&self.path).and_then(|m| m.modified()).ok()
    }

    /// Re-reads the file only when it changed on disk.
    pub fn current(&self) -> Dictionary {
        let modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        let mut cache = self.cache.lock().unwrap();
        if modified.is_none() || cache.0 != modified {
            let text = fs::read_to_string(&self.path).unwrap_or_default();
            *cache = (modified, Dictionary::parse(&text));
        }
        cache.1.clone()
    }

    /// Returns false when the term was already there.
    pub fn add_term(&self, term: &str) -> std::io::Result<bool> {
        let _writing = self.writing.lock().unwrap();
        let dict = self.current();
        if dict.terms.iter().any(|t| t.eq_ignore_ascii_case(term)) {
            return Ok(false);
        }
        let mut file = fs::OpenOptions::new().append(true).create(true).open(&self.path)?;
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        let sep = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
        writeln!(file, "{sep}{term}")?;
        Ok(true)
    }

    /// Replaces the file's text with `edit(current)` when it returns Some.
    pub fn rewrite(&self, edit: impl FnOnce(&str) -> Option<String>) -> std::io::Result<bool> {
        let _writing = self.writing.lock().unwrap();
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        let Some(updated) = edit(&text) else { return Ok(false) };
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, updated)?;
        fs::rename(tmp, &self.path)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_whole_phrases_only() {
        assert_eq!(replace_phrase("btw it works", "btw", "by the way"), "by the way it works");
        assert_eq!(replace_phrase("abtw stays", "btw", "x"), "abtw stays");
        assert_eq!(
            replace_phrase("Send My Email Address now", "my email address", "a@b.c"),
            "Send a@b.c now"
        );
    }

    #[test]
    fn parses_terms_and_replacements() {
        let d = Dictionary::parse("# c\nFoo\nbtw -> by the way\n\nBar\n");
        assert_eq!(d.terms, vec!["Foo", "Bar"]);
        assert_eq!(d.replacements, vec![("btw".into(), "by the way".into())]);
        assert_eq!(d.vocabulary(), vec!["Bar", "Foo"]);
    }
}
