use windows::{
    core::{Interface, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        UI::Accessibility::{
            CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationTextPattern, IUIAutomationTextPattern2,
            IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
            UIA_TextPattern2Id, UIA_TextPatternId,
        },
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
                KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_SHIFT,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO},
        },
    },
};

use super::Target;
use crate::fit::{self, Around};

const VK_C: VIRTUAL_KEY = VIRTUAL_KEY(0x43);
const VK_V: VIRTUAL_KEY = VIRTUAL_KEY(0x56);

pub const TERMINALS: &[&str] = &[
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

/// Returns false when Windows blocked the input, for example while UAC or the
/// lock screen is up.
fn chord(mods: &[VIRTUAL_KEY], vk: VIRTUAL_KEY) -> bool {
    let mut inputs: Vec<INPUT> = mods.iter().map(|&m| key(m, false)).collect();
    inputs.push(key(vk, false));
    inputs.push(key(vk, true));
    inputs.extend(mods.iter().rev().map(|&m| key(m, true)));
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

pub fn tap(vk: VIRTUAL_KEY) {
    chord(&[], vk);
}

pub fn send_paste(terminal: bool) -> bool {
    if terminal {
        chord(&[VK_CONTROL, VK_SHIFT], VK_V)
    } else {
        chord(&[VK_CONTROL], VK_V)
    }
}

/// The user is usually still holding Ctrl from Ctrl + Caps Lock.
pub fn send_copy() {
    if unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0 {
        tap(VK_C);
    } else {
        chord(&[VK_CONTROL], VK_C);
    }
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

/// The text around the caret or selection in the focused control, through UI
/// Automation. None when the control doesn't expose its text.
pub fn surroundings() -> Option<Around> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let around = read_around();
        if com.is_ok() {
            CoUninitialize();
        }
        around
    }
}

unsafe fn read_around() -> Option<Around> {
    let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
    // A hung app would otherwise hold this thread for UI Automation's default 20 s.
    if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
        let _ = uia2.SetConnectionTimeout(500);
        let _ = uia2.SetTransactionTimeout(500);
    }
    let focused = uia.GetFocusedElement().ok()?;
    let pattern: IUIAutomationTextPattern = focused.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
    let selection = pattern.GetSelection().ok()?;
    let range = if selection.Length().ok()? > 0 {
        selection.GetElement(0).ok()?
    } else {
        let pattern2: IUIAutomationTextPattern2 = focused.GetCurrentPatternAs(UIA_TextPattern2Id).ok()?;
        let mut active = Default::default();
        pattern2.GetCaretRange(&mut active).ok()?
    };
    // Edge moves a range past the edge of a field into the page around it; the
    // pattern's document range is the field alone.
    let field = pattern.DocumentRange().ok()?;
    let text = |r: &IUIAutomationTextRange| r.GetText(-1).ok().map(|s| s.to_string().replace("\r\n", "\n").replace('\r', "\n"));

    let before = range.Clone().ok()?;
    before.MoveEndpointByRange(TextPatternRangeEndpoint_End, &range, TextPatternRangeEndpoint_Start).ok()?;
    let _ = before.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -(fit::BEFORE as i32));
    if before.CompareEndpoints(TextPatternRangeEndpoint_Start, &field, TextPatternRangeEndpoint_Start).ok()? < 0 {
        before.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &field, TextPatternRangeEndpoint_Start).ok()?;
    }
    let before = text(&before)?;
    let skip = before.chars().count().saturating_sub(fit::BEFORE);

    // At the end of a field, Edge fails the move rather than moving zero characters.
    let after = (|| {
        let after = range.Clone().ok()?;
        after.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &range, TextPatternRangeEndpoint_End).ok()?;
        after.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, fit::AFTER as i32).ok()?;
        if after.CompareEndpoints(TextPatternRangeEndpoint_End, &field, TextPatternRangeEndpoint_End).ok()? > 0 {
            after.MoveEndpointByRange(TextPatternRangeEndpoint_End, &field, TextPatternRangeEndpoint_End).ok()?;
        }
        text(&after)
    })();
    Some(Around { before: before.chars().skip(skip).collect(), after: after.unwrap_or_default() })
}

pub fn foreground() -> Target {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // The focused control inside the window, where the app exposes one.
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let focus = if GetGUIThreadInfo(thread, &mut gui).is_ok() && !gui.hwndFocus.is_invalid() {
            gui.hwndFocus
        } else {
            hwnd
        };
        let mut app = String::new();
        let mut elevated = false;
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                app = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
            }
            let we_are_elevated = token_elevated(GetCurrentProcess()).unwrap_or(false);
            // A medium-integrity process can't open an elevated process's token.
            elevated = !we_are_elevated && token_elevated(process).unwrap_or(true);
            let _ = CloseHandle(process);
        }
        Target { app, window: focus.0 as usize, elevated, own: pid == std::process::id() }
    }
}
