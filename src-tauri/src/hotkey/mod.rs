//! Takes over Caps Lock.
//!
//! Caps Lock alone never toggles capitals; it drives dictation instead.
//! Shift + Caps Lock still toggles real caps lock, and Ctrl + Caps Lock adds the
//! selected text to the dictionary. Esc is only captured while recording.
//! The platform hooks must return quickly, so they only forward events.

use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
    OnceLock,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::{ensure_caps_off, shutdown, start_hook};
#[cfg(windows)]
pub use windows::{ensure_caps_off, shutdown, start_hook};

#[derive(Debug, Clone, Copy)]
pub enum Key {
    CapsDown,
    CapsUp,
    Escape,
    AddSelection,
}

type Sink = Box<dyn Fn(Key) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();
/// Set while a dictation is running so Esc cancels it instead of reaching the app.
pub static ESC_ARMED: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);
static CAPS: AtomicU8 = AtomicU8::new(UP);

const UP: u8 = 0;
const OURS: u8 = 1;
const PASS: u8 = 2;
const ADD: u8 = 3;

pub fn start(sink: impl Fn(Key) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(sink));
    start_hook();
}

fn send(key: Key) {
    if let Some(sink) = SINK.get() {
        sink(key);
    }
}

/// What to do with a Caps Lock press or release.
enum Caps {
    Swallow,
    /// Shift was held: behave as real caps lock.
    Pass,
}

fn on_caps(down: bool, shift: bool, ctrl: bool) -> Caps {
    let state = CAPS.load(Relaxed);
    if down {
        if state != UP {
            return if state == PASS { Caps::Pass } else { Caps::Swallow }; // auto-repeat
        }
        if shift {
            CAPS.store(PASS, Relaxed);
            return Caps::Pass;
        }
        if ctrl {
            CAPS.store(ADD, Relaxed);
            send(Key::AddSelection);
            return Caps::Swallow;
        }
        CAPS.store(OURS, Relaxed);
        send(Key::CapsDown);
        Caps::Swallow
    } else {
        CAPS.store(UP, Relaxed);
        match state {
            OURS => {
                send(Key::CapsUp);
                Caps::Swallow
            }
            PASS => Caps::Pass,
            _ => Caps::Swallow,
        }
    }
}

/// Returns true when the Esc event should be swallowed.
fn on_escape(down: bool) -> bool {
    if down && ESC_ARMED.load(Relaxed) {
        // A held key repeats its key-down; only the first counts as a press, so
        // holding Esc can't answer "Esc again to discard" by itself.
        if !ESC_SWALLOWED.swap(true, Relaxed) {
            send(Key::Escape);
        }
        return true;
    }
    !down && ESC_SWALLOWED.swap(false, Relaxed)
}
