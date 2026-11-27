//! Low-level keyboard hook. It ignores injected keys, including Dictate's own
//! paste and Caps Lock taps. With DICTATE_TEST_KEYS=1 set it also accepts injected
//! keys whose dwExtraInfo is TEST_MARK, so a script can drive dictation in tests.

use windows::Win32::{
    Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_SHIFT},
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
            WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

use super::{on_caps, on_escape, Caps};

fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}

/// "DICT" in ASCII.
const TEST_MARK: usize = 0x4449_4354;
static TEST_KEYS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let injected = kb.flags.0 & LLKHF_INJECTED.0 != 0;
        let test = injected
            && kb.dwExtraInfo == TEST_MARK
            && *TEST_KEYS.get_or_init(|| std::env::var_os("DICTATE_TEST_KEYS").is_some_and(|v| v == "1"));
        if !injected || test {
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            if kb.vkCode == VK_CAPITAL.0 as u32 && (down || up) {
                if let Caps::Swallow = on_caps(down, held(VK_SHIFT), held(VK_CONTROL)) {
                    return LRESULT(1);
                }
            } else if kb.vkCode == VK_ESCAPE.0 as u32 && (down || up) && on_escape(down) {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

pub fn start_hook() {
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

pub fn shutdown() {}
