//! Pastes text into the focused app through the clipboard, then restores the
//! clipboard. Terminals get Ctrl+Shift+V; everything else gets Ctrl+V.

use std::{thread, time::Duration};

use arboard::{Clipboard, SetExtWindows};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
                KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_SHIFT,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
};

const VK_C: VIRTUAL_KEY = VIRTUAL_KEY(0x43);
const VK_V: VIRTUAL_KEY = VIRTUAL_KEY(0x56);

const TERMINALS: &[&str] = &[
    "windowsterminal.exe",
    "openconsole.exe",
    "conhost.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wezterm-gui.exe",
    "alacritty.exe",
    "mintty.exe",
    "hyper.exe",
    "tabby.exe",
    "warp.exe",
    "kitty.exe",
];

#[derive(Clone, Debug)]
pub struct Target {
    pub exe: String,
    pub elevated: bool,
}

impl Target {
    pub fn is_terminal(&self) -> bool {
        TERMINALS.contains(&self.exe.as_str())
    }
}

pub enum Outcome {
    Pasted,
    /// The target app runs as administrator, so Windows blocks simulated keys.
    CopiedOnly,
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn chord(mods: &[VIRTUAL_KEY], vk: VIRTUAL_KEY) {
    let mut inputs: Vec<INPUT> = mods.iter().map(|&m| key(m, false)).collect();
    inputs.push(key(vk, false));
    inputs.push(key(vk, true));
    inputs.extend(mods.iter().rev().map(|&m| key(m, true)));
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn tap(vk: VIRTUAL_KEY) {
    chord(&[], vk);
}

fn token_elevated(process: HANDLE) -> Option<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
        Some(elevation.TokenIsElevated != 0)
    }
}

pub fn foreground() -> Target {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut exe = String::new();
        let mut elevated = false;
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                exe = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
            }
            let we_are_elevated = token_elevated(GetCurrentProcess()).unwrap_or(false);
            // A medium-integrity process can't open an elevated process's token.
            elevated = !we_are_elevated && token_elevated(process).unwrap_or(true);
            let _ = CloseHandle(process);
        }
        Target { exe, elevated }
    }
}

pub fn paste(text: &str, target: &Target) -> anyhow::Result<Outcome> {
    let mut clipboard = Clipboard::new()?;
    let previous = clipboard.get_text().ok();
    clipboard.set().exclude_from_history().text(text)?;
    if target.elevated {
        return Ok(Outcome::CopiedOnly);
    }
    if target.is_terminal() {
        chord(&[VK_CONTROL, VK_SHIFT], VK_V);
    } else {
        chord(&[VK_CONTROL], VK_V);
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
    let ctrl_held = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0;
    if ctrl_held {
        tap(VK_C);
    } else {
        chord(&[VK_CONTROL], VK_C);
    }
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
