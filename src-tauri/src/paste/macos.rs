use std::ffi::c_void;

use objc2_app_kit::NSWorkspace;

use super::Target;
use crate::fit::{self, Around};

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

type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CFRange {
    location: isize,
    length: isize,
}

const AX_VALUE_CF_RANGE: u32 = 4;
const CF_NUMBER_SINT64: i32 = 4;
const CF_STRING_UTF8: u32 = 0x0800_0100;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(element: CFTypeRef, attribute: CFTypeRef, value: *mut CFTypeRef) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        attribute: CFTypeRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> bool;
    fn AXIsProcessTrusted() -> bool;
}

/// Why `surroundings` found nothing, for `--read-around`.
pub fn diagnose() -> String {
    unsafe {
        let Some(system) = Cf::new(AXUIElementCreateApplication(foreground().window as i32)) else { return "no app element".into() };
        let name = Cf::string("AXFocusedUIElement").unwrap();
        let mut value: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(system.0, name.0, &mut value);
        if err != 0 {
            return format!("trusted={} focused element error {err}", AXIsProcessTrusted());
        }
        let Some(focused) = Cf::new(value) else { return "no focused element".into() };
        let name = Cf::string("AXSelectedTextRange").unwrap();
        let mut range: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(focused.0, name.0, &mut range);
        if !range.is_null() {
            CFRelease(range);
        }
        format!("trusted={} selected range error {err}", AXIsProcessTrusted())
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithBytes(alloc: CFTypeRef, bytes: *const u8, len: isize, encoding: u32, external: bool) -> CFTypeRef;
    fn CFStringGetLength(string: CFTypeRef) -> isize;
    fn CFStringGetCharacters(string: CFTypeRef, range: CFRange, buffer: *mut u16);
    fn CFStringGetTypeID() -> usize;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: CFTypeRef, kind: i32, out: *mut c_void) -> bool;
}

/// An owned Core Foundation object.
struct Cf(CFTypeRef);

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

impl Cf {
    fn new(ptr: CFTypeRef) -> Option<Cf> {
        (!ptr.is_null()).then_some(Cf(ptr))
    }

    fn string(text: &str) -> Option<Cf> {
        Cf::new(unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, CF_STRING_UTF8, false) })
    }

    fn attribute(&self, name: &str) -> Option<Cf> {
        let name = Cf::string(name)?;
        let mut value: CFTypeRef = std::ptr::null();
        (unsafe { AXUIElementCopyAttributeValue(self.0, name.0, &mut value) } == 0).then(|| Cf::new(value))?
    }

    fn text(&self) -> Option<String> {
        unsafe {
            if CFGetTypeID(self.0) != CFStringGetTypeID() {
                return None;
            }
            let len = CFStringGetLength(self.0);
            let mut buf = vec![0u16; len as usize];
            CFStringGetCharacters(self.0, CFRange { location: 0, length: len }, buf.as_mut_ptr());
            Some(String::from_utf16_lossy(&buf))
        }
    }

    fn string_for_range(&self, range: CFRange) -> Option<String> {
        if range.length <= 0 {
            return Some(String::new());
        }
        let name = Cf::string("AXStringForRange")?;
        let param = Cf::new(unsafe { AXValueCreate(AX_VALUE_CF_RANGE, &range as *const _ as *const c_void) })?;
        let mut value: CFTypeRef = std::ptr::null();
        let ok = unsafe { AXUIElementCopyParameterizedAttributeValue(self.0, name.0, param.0, &mut value) } == 0;
        ok.then(|| Cf::new(value))??.text()
    }
}

/// The text around the caret or selection in the focused field, through the
/// Accessibility API. None when the field doesn't expose its text.
pub fn surroundings() -> Option<Around> {
    unsafe {
        // The system-wide element answers "cannot complete" (-25204) for TextEdit.
        let app = Cf::new(AXUIElementCreateApplication(foreground().window as i32))?;
        // A hung app would otherwise hold this thread for the default 6 s.
        AXUIElementSetMessagingTimeout(app.0, 0.5);
        let focused = app.attribute("AXFocusedUIElement")?;
        AXUIElementSetMessagingTimeout(focused.0, 0.5);
        let range_value = focused.attribute("AXSelectedTextRange")?;
        let mut selection = CFRange::default();
        if !AXValueGetValue(range_value.0, AX_VALUE_CF_RANGE, &mut selection as *mut _ as *mut c_void) {
            return None;
        }
        // Some controls report no caret as a negative or NSNotFound location.
        if selection.location < 0 || selection.length < 0 || selection.location > i32::MAX as isize {
            return None;
        }
        let start = (selection.location - fit::BEFORE as isize).max(0);
        let before = focused.string_for_range(CFRange { location: start, length: selection.location - start })?;
        let end = selection.location + selection.length;
        let total = focused.attribute("AXNumberOfCharacters").and_then(|n| {
            let mut total = 0i64;
            let number = CFGetTypeID(n.0) == CFNumberGetTypeID();
            (number && CFNumberGetValue(n.0, CF_NUMBER_SINT64, &mut total as *mut _ as *mut c_void)).then_some(total as isize)
        });
        // Without the length, a range past the end could fail; treat the text after as unknown.
        let after_len = total.map_or(0, |t| (t - end).clamp(0, fit::AFTER as isize));
        let after = focused.string_for_range(CFRange { location: end, length: after_len }).unwrap_or_default();
        // Rich text controls end lines with \r; the fitting rules look for \n.
        let lines = |s: String| s.replace("\r\n", "\n").replace('\r', "\n");
        Some(Around { before: lines(before), after: lines(after) })
    }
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
