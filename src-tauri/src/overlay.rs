//! The floating pill. It never takes focus: text must land in the app the user
//! was typing in, so it is shown with SW_SHOWNOACTIVATE and WS_EX_NOACTIVATE.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
            HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        },
    },
};

const WIDTH: f64 = 280.0;
const HEIGHT: f64 = 56.0;
const MARGIN_BOTTOM: f64 = 20.0;

#[derive(Clone, Serialize)]
pub struct View {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("overlay")
}

fn hwnd(w: &WebviewWindow) -> Option<HWND> {
    w.hwnd().ok().map(|h| HWND(h.0 as _))
}

pub fn init(app: &AppHandle) {
    if let Some(w) = window(app) {
        let _ = w.set_ignore_cursor_events(true);
        if let Some(h) = hwnd(&w) {
            unsafe {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize);
            }
        }
    }
}

/// Bottom centre of the monitor the user is working on, above the taskbar.
fn place_and_show(h: HWND) {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = dpi_x as f64 / 96.0;
        let (w, hgt) = ((WIDTH * scale) as i32, (HEIGHT * scale) as i32);
        let work = info.rcWork;
        let x = work.left + (work.right - work.left - w) / 2;
        let y = work.bottom - hgt - (MARGIN_BOTTOM * scale) as i32;
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, hgt, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn show(app: &AppHandle, view: View) {
    let Some(w) = window(app) else { return };
    let _ = app.emit_to("overlay", "overlay", view.clone());
    let interactive = view.state == "handsfree";
    let _ = w.set_ignore_cursor_events(!interactive);
    if let Some(h) = hwnd(&w) {
        place_and_show(h);
    }
}

pub fn hide(app: &AppHandle) {
    let Some(w) = window(app) else { return };
    let _ = app.emit_to("overlay", "overlay", View { state: "hidden", text: None });
    let _ = w.set_ignore_cursor_events(true);
    if let Some(h) = hwnd(&w) {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

pub fn level(app: &AppHandle, value: f32) {
    let _ = app.emit_to("overlay", "level", value);
}
