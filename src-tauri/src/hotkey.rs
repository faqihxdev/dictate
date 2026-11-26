//! Low-level keyboard hook that takes over Caps Lock.
//!
//! Caps Lock alone never toggles capitals; it drives dictation instead.
//! Shift + Caps Lock still toggles real caps lock, and Ctrl + Caps Lock adds the
//! selected text to the dictionary. Esc is only captured while recording.
//! The hook callback must return quickly, so it only forwards events.

use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
    OnceLock,
};

use windows::Win32::{
    Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_SHIFT},
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
            WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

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

fn send(key: Key) {
    if let Some(sink) = SINK.get() {
        sink(key);
    }
}

fn held(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}

/// Returns true when the Caps Lock event should be swallowed.
fn on_caps(down: bool) -> bool {
    let state = CAPS.load(Relaxed);
    if down {
        if state != UP {
            return state != PASS; // auto-repeat
        }
        if held(VK_SHIFT) {
            CAPS.store(PASS, Relaxed);
            return false;
        }
        if held(VK_CONTROL) {
            CAPS.store(ADD, Relaxed);
            send(Key::AddSelection);
            return true;
        }
        CAPS.store(OURS, Relaxed);
        send(Key::CapsDown);
        true
    } else {
        CAPS.store(UP, Relaxed);
        match state {
            OURS => {
                send(Key::CapsUp);
                true
            }
            PASS => false,
            _ => true,
        }
    }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let injected = kb.flags.0 & LLKHF_INJECTED.0 != 0;
        if !injected {
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            if kb.vkCode == VK_CAPITAL.0 as u32 && (down || up) {
                if on_caps(down) {
                    return LRESULT(1);
                }
            } else if kb.vkCode == VK_ESCAPE.0 as u32 {
                if down && ESC_ARMED.load(Relaxed) {
                    ESC_SWALLOWED.store(true, Relaxed);
                    send(Key::Escape);
                    return LRESULT(1);
                }
                if up && ESC_SWALLOWED.swap(false, Relaxed) {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

pub fn start(sink: impl Fn(Key) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(sink));
    std::thread::Builder::new()
        .name("hotkey".into())
        .spawn(|| unsafe {
            let module = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0);
            if hook.is_err() {
                log::error!("could not install keyboard hook");
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
        })
        .expect("spawn hotkey thread");
}

/// Caps Lock no longer toggles once the hook runs, so make sure it isn't stuck on.
pub fn ensure_caps_off() {
    if unsafe { GetKeyState(VK_CAPITAL.0 as i32) } & 1 != 0 {
        crate::paste::tap(VK_CAPITAL);
    }
}
