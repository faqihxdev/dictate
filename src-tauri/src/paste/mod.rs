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
#[cfg(target_os = "macos")]
pub use macos::diagnose;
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
    /// One of Dictate's own windows, such as Settings.
    pub own: bool,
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
    /// On the clipboard because the target can't take simulated keys.
    CopiedOnly,
    /// On the clipboard because focus moved away from where the user released.
    Moved,
}

/// The paste shortcut to show when the user has to paste by hand.
pub const MANUAL_PASTE: &str = if cfg!(target_os = "macos") { "⌘V" } else { "Ctrl+V" };

/// Leaves the text on the clipboard for the user to paste.
pub fn copy(text: &str) -> anyhow::Result<()> {
    Clipboard::new()?.set().exclude_from_history().text(text)?;
    Ok(())
}

/// What was on the clipboard before Dictate borrowed it.
enum Previous {
    Text(String),
    Image(arboard::ImageData<'static>),
}

pub fn paste(text: &str, target: &Target) -> anyhow::Result<Outcome> {
    let mut clipboard = Clipboard::new()?;
    let previous = match clipboard.get_text() {
        Ok(t) => Some(Previous::Text(t)),
        Err(_) => clipboard.get_image().ok().map(|i| Previous::Image(i.to_owned_img())),
    };
    clipboard.set().exclude_from_history().text(text)?;
    if target.elevated {
        return Ok(Outcome::CopiedOnly);
    }
    // Setting the clipboard takes a moment; focus may have moved meanwhile.
    if !platform::foreground().same_window(target) {
        return Ok(Outcome::Moved);
    }
    if !platform::send_paste(target.is_terminal()) {
        return Ok(Outcome::CopiedOnly);
    }
    if let Some(previous) = previous {
        let ours = text.to_string();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            if let Ok(mut clipboard) = Clipboard::new() {
                if clipboard.get_text().ok().as_deref() == Some(ours.as_str()) {
                    let restore = clipboard.set().exclude_from_history();
                    let _ = match previous {
                        Previous::Text(t) => restore.text(t),
                        Previous::Image(i) => restore.image(i),
                    };
                }
            }
        });
    }
    Ok(Outcome::Pasted)
}

/// Reads the text around the cursor in the focused field on a thread of its own,
/// since a busy app can take a while to answer.
pub fn read_around() -> tokio::sync::oneshot::Receiver<Option<crate::fit::Around>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    thread::spawn(move || {
        let _ = tx.send(platform::surroundings());
    });
    rx
}

/// Copies the current selection (the user is holding Ctrl) and restores the clipboard.
pub fn read_selection() -> Option<String> {
    let mut clipboard = Clipboard::new().ok()?;
    let previous = match clipboard.get_text() {
        Ok(t) => Some(Previous::Text(t)),
        Err(_) => clipboard.get_image().ok().map(|i| Previous::Image(i.to_owned_img())),
    };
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
    let restore = clipboard.set().exclude_from_history();
    let _ = match previous {
        Some(Previous::Text(t)) => restore.text(t),
        Some(Previous::Image(i)) => restore.image(i),
        None => clipboard.clear(),
    };
    selection
}
