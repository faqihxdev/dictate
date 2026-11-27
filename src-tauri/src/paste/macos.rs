use std::ffi::c_void;

use objc2_app_kit::NSWorkspace;

use super::Target;

pub const TERMINALS: &[&str] = &[
    "com.apple.terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "dev.warp.warp-stable",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
    "org.alacritty",
    "co.zeit.hyper",
    "org.tabby",
];

const KEY_C: u16 = 8;
const KEY_V: u16 = 9;
const FLAG_COMMAND: u64 = 0x10_0000;
const HID_SYSTEM_STATE: i32 = 1;
const HID_EVENT_TAP: u32 = 0;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceCreate(state: i32) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(source: *mut c_void, keycode: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
}

/// Posts Cmd + key with only Command set, so a held Ctrl doesn't change the shortcut.
/// Returns false when the key events couldn't be created.
fn command(keycode: u16) -> bool {
    let mut sent = true;
    unsafe {
        let source = CGEventSourceCreate(HID_SYSTEM_STATE);
        for down in [true, false] {
            let event = CGEventCreateKeyboardEvent(source, keycode, down);
            if event.is_null() {
                sent = false;
                continue;
            }
            CGEventSetFlags(event, FLAG_COMMAND);
            CGEventPost(HID_EVENT_TAP, event);
            CFRelease(event);
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
    sent
}

pub fn send_paste(_terminal: bool) -> bool {
    command(KEY_V)
}

pub fn send_copy() {
    command(KEY_C);
}

pub fn foreground() -> Target {
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    let app = front
        .as_ref()
        .and_then(|a| a.bundleIdentifier())
        .map(|id| id.to_string().to_lowercase())
        .unwrap_or_default();
    let window = front.map(|a| a.processIdentifier() as usize).unwrap_or(0);
    Target { app, window, elevated: false, own: window == std::process::id() as usize }
}
