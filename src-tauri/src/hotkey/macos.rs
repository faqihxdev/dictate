//! macOS reports Caps Lock only as a lock toggle, never as a held key. While
//! Dictate runs, Caps Lock is remapped to F18 with `hidutil`, and an event tap
//! turns F18 presses and releases into Caps Lock events. Real caps lock is set
//! through IOKit. The tap needs the Accessibility permission.

use std::{
    ffi::{c_char, c_void},
    process::Command,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
    thread,
    time::Duration,
};

use super::{on_caps, on_escape, Caps};

type CFTypeRef = *const c_void;

const CAPS_USAGE: u64 = 0x7_0000_0039;
const F18_USAGE: u64 = 0x7_0000_006D;
const F18_KEYCODE: i64 = 79;
const ESC_KEYCODE: i64 = 53;

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const TAP_DEFAULT: u32 = 0;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
const FIELD_KEYCODE: u32 = 9;
const FLAG_SHIFT: u64 = 0x2_0000;
const FLAG_CONTROL: u64 = 0x4_0000;

const HID_PARAM_CONNECT: u32 = 1;
const CAPS_LOCK_STATE: i32 = 1;

type TapCallback = extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(tap: u32, place: u32, options: u32, mask: u64, callback: TapCallback, info: *mut c_void) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *mut c_void) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFMachPortCreateRunLoopSource(alloc: CFTypeRef, port: *mut c_void, order: isize) -> *mut c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: CFTypeRef);
    fn CFRunLoopRun();
    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    static kCFRunLoopCommonModes: CFTypeRef;
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
    static kAXTrustedCheckOptionPrompt: CFTypeRef;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOHIDGetModifierLockState(connect: u32, selector: i32, state: *mut bool) -> i32;
    fn IOHIDSetModifierLockState(connect: u32, selector: i32, state: bool) -> i32;
}

extern "C" {
    static mach_task_self_: u32;
}

static TAP: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static REMAPPED: AtomicBool = AtomicBool::new(false);

extern "C" fn callback(_proxy: *mut c_void, kind: u32, event: *mut c_void, _info: *mut c_void) -> *mut c_void {
    if kind == TAP_DISABLED_BY_TIMEOUT || kind == TAP_DISABLED_BY_USER {
        let tap = TAP.load(Ordering::Relaxed);
        if !tap.is_null() {
            unsafe { CGEventTapEnable(tap, true) };
        }
        return event;
    }
    if kind != KEY_DOWN && kind != KEY_UP {
        return event;
    }
    let down = kind == KEY_DOWN;
    let keycode = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) };
    if keycode == F18_KEYCODE {
        let flags = unsafe { CGEventGetFlags(event) };
        let was_up = super::CAPS.load(Ordering::Relaxed) == super::UP;
        if let Caps::Pass = on_caps(down, flags & FLAG_SHIFT != 0, flags & FLAG_CONTROL != 0) {
            if down && was_up {
                thread::spawn(toggle_caps_lock);
            }
        }
        return null_mut();
    }
    if keycode == ESC_KEYCODE && on_escape(down) {
        return null_mut();
    }
    event
}

/// Shows the system prompt once, then waits until the user allows Dictate.
fn wait_for_accessibility() {
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks as *const _,
            &kCFTypeDictionaryValueCallBacks as *const _,
        );
        let trusted = AXIsProcessTrustedWithOptions(options);
        CFRelease(options);
        if trusted {
            return;
        }
        while !AXIsProcessTrustedWithOptions(std::ptr::null()) {
            thread::sleep(Duration::from_secs(1));
        }
    }
}

pub fn start_hook() {
    if crate::settings::test_run() {
        return;
    }
    thread::Builder::new()
        .name("hotkey".into())
        .spawn(|| unsafe {
            wait_for_accessibility();
            let mask = (1u64 << KEY_DOWN) | (1u64 << KEY_UP);
            let tap = CGEventTapCreate(SESSION_TAP, HEAD_INSERT, TAP_DEFAULT, mask, callback, null_mut());
            if tap.is_null() {
                log::error!("could not create the keyboard event tap");
                return;
            }
            TAP.store(tap, Ordering::Relaxed);
            remap(true);
            ensure_caps_off();
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            CFRunLoopRun();
        })
        .expect("spawn hotkey thread");
}

/// Runs `f` with a connection to the HID system, which owns the caps lock state.
fn with_hid_system<T>(f: impl FnOnce(u32) -> T) -> Option<T> {
    unsafe {
        let service = IOServiceGetMatchingService(0, IOServiceMatching(c"IOHIDSystem".as_ptr()));
        if service == 0 {
            return None;
        }
        let mut connect = 0u32;
        let opened = IOServiceOpen(service, mach_task_self_, HID_PARAM_CONNECT, &mut connect) == 0;
        let result = opened.then(|| f(connect));
        if opened {
            IOServiceClose(connect);
        }
        IOObjectRelease(service);
        result
    }
}

fn set_caps_lock(on: bool) {
    with_hid_system(|c| unsafe { IOHIDSetModifierLockState(c, CAPS_LOCK_STATE, on) });
}

fn toggle_caps_lock() {
    with_hid_system(|c| unsafe {
        let mut on = false;
        IOHIDGetModifierLockState(c, CAPS_LOCK_STATE, &mut on);
        IOHIDSetModifierLockState(c, CAPS_LOCK_STATE, !on);
    });
}

pub fn ensure_caps_off() {
    if TAP.load(Ordering::Relaxed).is_null() {
        return; // Caps Lock still works normally until the tap is running.
    }
    set_caps_lock(false);
}

/// Current `hidutil` key mappings as (source, destination) usage pairs.
fn mappings() -> Vec<(u64, u64)> {
    let Ok(out) = Command::new("/usr/bin/hidutil").args(["property", "--get", "UserKeyMapping"]).output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let number = |block: &str, key: &str| -> Option<u64> {
        let rest = &block[block.find(key)? + key.len()..];
        rest.trim_start_matches([' ', '=']).split(';').next()?.trim().parse().ok()
    };
    text.split('{')
        .skip(1)
        .filter_map(|block| Some((number(block, "MappingSrc")?, number(block, "MappingDst")?)))
        .collect()
}

/// Adds or removes the Caps Lock to F18 mapping, keeping any other mappings.
fn remap(on: bool) {
    let mut list: Vec<(u64, u64)> = mappings().into_iter().filter(|&(src, _)| src != CAPS_USAGE).collect();
    if on {
        list.push((CAPS_USAGE, F18_USAGE));
    }
    let entries: Vec<String> = list
        .iter()
        .map(|(src, dst)| format!(r#"{{"HIDKeyboardModifierMappingSrc":{src},"HIDKeyboardModifierMappingDst":{dst}}}"#))
        .collect();
    let json = format!(r#"{{"UserKeyMapping":[{}]}}"#, entries.join(","));
    let ok = Command::new("/usr/bin/hidutil")
        .args(["property", "--set", &json])
        .output()
        .is_ok_and(|o| o.status.success());
    REMAPPED.store(on && ok, Ordering::Relaxed);
}

/// Gives Caps Lock back to macOS when Dictate quits.
pub fn shutdown() {
    if REMAPPED.load(Ordering::Relaxed) {
        remap(false);
    }
}
