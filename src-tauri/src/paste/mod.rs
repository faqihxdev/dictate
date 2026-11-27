//! Pastes text into the focused app through the clipboard, then restores the
//! clipboard. On Windows terminals get Ctrl+Shift+V and everything else Ctrl+V;
//! on macOS everything gets Cmd+V.

use std::{thread, time::Duration};

use arboard::Clipboard;
#[cfg(target_os = "macos")]
use arboard::SetExtApple as _;
#[cfg(windows)]
use arboard::SetExtWindows as _;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

pub use platform::foreground;
#[cfg(windows)]
pub use windows::tap;

#[derive(Clone, Debug)]
pub struct Target {
    /// Lowercase exe name on Windows, bundle identifier on macOS.
    pub app: String,
    /// The foreground window on Windows, the frontmost app's process on macOS.
    pub window: usize,
    /// The target runs as administrator, so Windows blocks simulated keys.
    pub elevated: bool,
}

impl Target {
    pub fn is_terminal(&self) -> bool {
        platform::TERMINALS.contains(&self.app.as_str())
    }

    pub fn same_window(&self, other: &Target) -> bool {
        self.app == other.app && self.window == other.window
    }

    /// The shortcut the user should press to paste into this app by hand.
    pub fn paste_shortcut(&self) -> &'static str {
        if cfg!(windows) && self.is_terminal() {
            "Ctrl+Shift+V"
        } else {
            MANUAL_PASTE
        }
    }
}

pub enum Outcome {
    Pasted,
    CopiedOnly,
}

/// The paste shortcut to show when the user has to paste by hand.
pub const MANUAL_PASTE: &str = if cfg!(target_os = "macos") { "⌘V" } else { "Ctrl+V" };

/// Leaves the text on the clipboard for the user to paste.
pub fn copy(text: &str) -> anyhow::Result<()> {
    Clipboard::new()?.set().exclude_from_history().text(text)?;
    Ok(())
}

pub fn paste(text: &str, target: &Target) -> anyhow::Result<Outcome> {
    let mut clipboard = Clipboard::new()?;
    let previous = clipboard.get_text().ok();
    clipboard.set().exclude_from_history().text(text)?;
    if target.elevated || !platform::send_paste(target.is_terminal()) {
        return Ok(Outcome::CopiedOnly);
    }
    if let Some(previous) = previous {
        let ours = text.to_string();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            if let Ok(mut clipboard) = Clipboard::new() {
                if clipboard.get_text().ok().as_deref() == Some(ours.as_str()) {
                    let _ = clipboard.set().exclude_from_history().text(previous);
                }
            }
        });
    }
    Ok(Outcome::Pasted)
}

/// Copies the current selection (the user is holding Ctrl) and restores the clipboard.
pub fn read_selection() -> Option<String> {
    let mut clipboard = Clipboard::new().ok()?;
    let previous = clipboard.get_text().ok();
    let _ = clipboard.clear();
    platform::send_copy();
    let mut selection = None;
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(20));
        if let Ok(text) = clipboard.get_text() {
            if !text.trim().is_empty() {
                selection = Some(text);
                break;
            }
        }
    }
    match previous {
        Some(previous) => {
            let _ = clipboard.set().exclude_from_history().text(previous);
        }
        None => {
            let _ = clipboard.clear();
        }
    }
    selection
}
