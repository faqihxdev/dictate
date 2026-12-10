//! The floating pill. It never takes focus: text must land in the app the user
//! was typing in. On Windows it is a WS_EX_NOACTIVATE window shown with
//! SWP_NOACTIVATE; on macOS it is a non-activating panel.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

/// The pill sits 14 px above the window's bottom edge to leave room for its shadow.
const MARGIN_BOTTOM: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "OverlayState"))]
#[serde(rename_all = "snake_case")]
pub enum State {
    Listening,
    Handsfree,
    Finishing,
    Done,
    Info,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "OverlayTone"))]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Ok,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "OverlayAction"))]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Stop,
    Cancel,
}

#[derive(Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "OverlayView"))]
pub struct View {
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub text: Option<String>,
    /// "ok" or "error": a check or "!" beside the text.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tone: Option<Tone>,
}

#[derive(Clone, Copy, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "OverlayConfig"))]
pub struct Config {
    pub hands_free_max_s: u32,
    pub warn_s: u32,
    pub silent: f32,
}

fn window_size(app: &AppHandle) -> (f64, f64) {
    app.config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "overlay")
        .map(|w| (w.width, w.height))
        .unwrap_or((280.0, 56.0))
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("overlay")
}

pub fn init(app: &AppHandle) {
    if let Some(w) = window(app) {
        // Once, while the window is still hidden, let tao make it click-through and
        // layered the way it renders correctly. Later toggles go through
        // platform::click_through, which never asks tao to re-apply its styles.
        let _ = w.set_ignore_cursor_events(true);
        platform::init(&w);
    }
}

pub fn show(app: &AppHandle, view: View) {
    let Some(w) = window(app) else { return };
    let _ = app.emit_to("overlay", "overlay", view.clone());
    let generation = TRACKING.fetch_add(1, Ordering::SeqCst) + 1;
    platform::click_through(&w, true);
    if view.state == State::Handsfree {
        track_cursor(w.clone(), generation);
    }
    platform::show(&w);
}

/// The page fades the pill out over FADE; the window hides after it, unless
/// something new was shown meanwhile.
pub fn hide(app: &AppHandle) {
    let Some(w) = window(app) else { return };
    let _ = app.emit_to("overlay", "overlay", View { state: State::Hidden, text: None, tone: None });
    let generation = TRACKING.fetch_add(1, Ordering::SeqCst) + 1;
    platform::click_through(&w, true);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FADE).await;
        if TRACKING.load(Ordering::SeqCst) == generation {
            platform::hide(&w);
        }
    });
}

const FADE: std::time::Duration = std::time::Duration::from_millis(110);

/// Bumped on every overlay change, so only the newest tracker keeps running.
static TRACKING: AtomicU64 = AtomicU64::new(0);
/// The pill's bounds inside the overlay window in CSS px, as the page reports them.
static PILL: Mutex<Option<[f64; 4]>> = Mutex::new(None);
/// How much larger than the display scale the page draws: Windows text scaling.
/// Stored as f64 bits; 1.0 until the page reports it.
static TEXT_SCALE: AtomicU64 = AtomicU64::new(0x3FF0_0000_0000_0000);

pub fn set_pill(rect: [f64; 4]) {
    *PILL.lock().unwrap() = Some(rect);
}

/// The page reports its device pixel ratio; dividing out the display scale leaves
/// the text scale, and the window grows by it so the page keeps its 280×56 layout.
pub fn set_pixel_ratio(app: &AppHandle, ratio: f64) {
    let Some(w) = window(app) else { return };
    let display = w.scale_factor().unwrap_or(1.0);
    let text = (ratio / display).clamp(1.0, 3.0);
    TEXT_SCALE.store(text.to_bits(), Ordering::SeqCst);
}

fn text_scale() -> f64 {
    f64::from_bits(TEXT_SCALE.load(Ordering::SeqCst))
}

/// The window is click-through except while the cursor is over the pill, so the
/// transparent area around the hands-free buttons never swallows clicks.
fn track_cursor(w: WebviewWindow, generation: u64) {
    tauri::async_runtime::spawn(async move {
        let mut catching = false;
        while TRACKING.load(Ordering::SeqCst) == generation {
            let over = (|| {
                let cursor = w.app_handle().cursor_position().ok()?;
                let origin = w.outer_position().ok()?;
                let scale = w.scale_factor().ok()? * text_scale();
                let (default_w, default_h) = window_size(w.app_handle());
                let [x, y, width, height] = PILL.lock().unwrap().unwrap_or([0.0, 0.0, default_w, default_h]);
                let (cx, cy) = ((cursor.x - origin.x as f64) / scale, (cursor.y - origin.y as f64) / scale);
                Some(cx >= x && cx <= x + width && cy >= y && cy <= y + height)
            })()
            .unwrap_or(false);
            if over != catching {
                catching = over;
                platform::click_through(&w, !over);
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    });
}

pub fn level(app: &AppHandle, value: f32) {
    let _ = app.emit_to("overlay", "level", value);
}

#[cfg(windows)]
mod platform {
    use tauri::{Manager, WebviewWindow};
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                GetForegroundWindow, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
                HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TRANSPARENT,
            },
        },
    };

    use super::{text_scale, window_size, MARGIN_BOTTOM};

    fn hwnd(w: &WebviewWindow) -> Option<HWND> {
        w.hwnd().ok().map(|h| HWND(h.0 as _))
    }

    pub fn init(w: &WebviewWindow) {
        if let Some(h) = hwnd(w) {
            unsafe {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize);
            }
        }
    }

    /// Sets the style directly. tao's set_ignore_cursor_events re-applies all of
    /// its window styles, and since this window is shown with SetWindowPos behind
    /// tao's back, tao believes it is hidden and hides it.
    pub fn click_through(w: &WebviewWindow, on: bool) {
        let Some(h) = hwnd(w) else { return };
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let next = if on { ex | WS_EX_TRANSPARENT.0 as isize } else { ex & !(WS_EX_TRANSPARENT.0 as isize) };
            if next != ex {
                SetWindowLongPtrW(h, GWL_EXSTYLE, next);
            }
        }
    }

    /// Bottom centre of the monitor the user is working on, above the taskbar.
    pub fn show(w: &WebviewWindow) {
        let Some(h) = hwnd(w) else { return };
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
            let page = scale * text_scale();
            let (base_w, base_h) = window_size(w.app_handle());
            let (width, height) = ((base_w * page) as i32, (base_h * page) as i32);
            let work = info.rcWork;
            let x = work.left + (work.right - work.left - width) / 2;
            let y = work.bottom - height - (MARGIN_BOTTOM * scale) as i32;
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    pub fn hide(w: &WebviewWindow) {
        if let Some(h) = hwnd(w) {
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::{define_class, ffi, rc::Retained, runtime::AnyObject, ClassType, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSPanel, NSResponder, NSScreen, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};
    use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize};
    use tauri::{Manager, WebviewWindow};

    use super::{text_scale, window_size, MARGIN_BOTTOM};

    /// Above normal and floating windows, like the system's own HUDs.
    const LEVEL: isize = 101;

    define_class!(
        #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "DictateOverlayPanel"]
        struct OverlayPanel;

        impl OverlayPanel {
            #[unsafe(method(canBecomeKeyWindow))]
            fn can_become_key_window(&self) -> bool {
                false
            }

            #[unsafe(method(canBecomeMainWindow))]
            fn can_become_main_window(&self) -> bool {
                false
            }
        }
    );

    fn with_window(w: &WebviewWindow, f: impl FnOnce(&NSWindow, MainThreadMarker) + Send + 'static) {
        let Ok(ptr) = w.ns_window() else { return };
        let ptr = ptr as usize;
        let _ = w.run_on_main_thread(move || {
            let Some(mtm) = MainThreadMarker::new() else { return };
            let window = unsafe { &*(ptr as *const NSWindow) };
            f(window, mtm);
        });
    }

    /// Turns tao's window into a non-activating panel, so clicking the pill's
    /// buttons never pulls focus away from the app being dictated into.
    pub fn init(w: &WebviewWindow) {
        with_window(w, |window, _| unsafe {
            let object = window as *const NSWindow as *mut AnyObject;
            ffi::object_setClass(object, OverlayPanel::class() as *const _ as *const _);
            let panel = &*(window as *const NSWindow as *const NSPanel);
            panel.setStyleMask(panel.styleMask() | NSWindowStyleMask::NonactivatingPanel);
            panel.setFloatingPanel(true);
            panel.setBecomesKeyOnlyIfNeeded(true);
            panel.setHidesOnDeactivate(false);
            panel.setLevel(LEVEL);
            panel.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::Stationary
                    | NSWindowCollectionBehavior::IgnoresCycle,
            );
        });
    }

    /// Bottom centre of the screen the user is working on, above the Dock.
    pub fn show(w: &WebviewWindow) {
        let (base_w, base_h) = window_size(w.app_handle());
        with_window(w, move |window, mtm| {
            let screen: Option<Retained<NSScreen>> = NSScreen::mainScreen(mtm);
            if let Some(screen) = screen {
                let area = screen.visibleFrame();
                let (width, height) = (base_w * text_scale(), base_h * text_scale());
                let origin = NSPoint::new(
                    area.origin.x + (area.size.width - width) / 2.0,
                    area.origin.y + MARGIN_BOTTOM,
                );
                window.setFrame_display(NSRect::new(origin, NSSize::new(width, height)), true);
            }
            window.orderFrontRegardless();
        });
    }

    pub fn hide(w: &WebviewWindow) {
        with_window(w, |window, _| window.orderOut(None));
    }

    pub fn click_through(w: &WebviewWindow, on: bool) {
        let _ = w.set_ignore_cursor_events(on);
    }
}
