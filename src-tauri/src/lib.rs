mod audio;
mod controller;
mod dictionary;
mod fit;
mod glass;
mod hotkey;
mod overlay;
mod paste;
mod recordings;
mod settings;
mod sounds;
mod stt;
mod sync;

use std::sync::Arc;

use serde::Serialize;
use settings::Settings;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, RunEvent, State, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_autostart::{AutoLaunchManager, MacosLauncher, ManagerExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

struct AppState {
    shared: Arc<controller::Shared>,
    events: UnboundedSender<controller::Event>,
    audio: Arc<audio::Audio>,
    retry_item: MenuItem<tauri::Wry>,
}

/// The Settings panel plus the room around it for its shadow, in CSS px.
const SETTINGS_WIDTH: f64 = 356.0;

/// Created on demand and destroyed on close, so only the overlay's webview stays resident.
pub fn show_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        focus(&w);
        return;
    }
    SETTINGS_SHOWN.store(false, std::sync::atomic::Ordering::SeqCst);
    // Hidden until the page reports its height through fit_settings.
    let builder = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("Dictate Settings")
        // Tall enough that the first measurement never wraps around a scrollbar.
        .inner_size(SETTINGS_WIDTH, 900.0)
        .visible(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .center()
        // The page draws the whole window: see glass.rs for the blur behind it.
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .focused(!settings::test_run())
        // Windows may focus a window that is shown later, unless it can't take focus at all.
        .focusable(!settings::test_run())
        .theme(Some(Theme::Dark));
    // Reuse the overlay's args from tauri.conf.json so both windows share one WebView2 engine.
    #[cfg(windows)]
    let builder = match app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "overlay")
        .and_then(|w| w.additional_browser_args.as_deref())
    {
        Some(args) => builder.additional_browser_args(args),
        None => builder,
    };
    if let Ok(w) = builder.build() {
        // Shown anyway if the page never reports its height.
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            reveal(&w);
        });
    }
}

/// Whether the current Settings window has been shown since it was created.
static SETTINGS_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn reveal(w: &WebviewWindow) {
    if !SETTINGS_SHOWN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let _ = w.center();
        let _ = w.show();
        focus(w);
    }
}

fn focus(w: &WebviewWindow) {
    if !settings::test_run() {
        let _ = w.set_focus();
    }
}

/// Sizes Settings to its content, capped to the screen, then shows it. The page
/// reports its height in CSS px and its device pixel ratio, which includes Windows
/// text scaling. Returns whether all of it fits; past the cap, the page scrolls.
#[tauri::command]
fn fit_settings(app: AppHandle, height: f64, ratio: f64) -> bool {
    let Some(w) = app.get_webview_window("settings") else { return false };
    let (Ok(scale), Ok(Some(monitor))) = (w.scale_factor(), w.current_monitor()) else {
        reveal(&w);
        return false;
    };
    let ratio = ratio.max(scale);
    let area = monitor.work_area();
    let (wanted, most) = (height * ratio, area.size.height as f64);
    let width = (SETTINGS_WIDTH * ratio).min(area.size.width as f64);
    let height = wanted.min(most);
    let _ = w.set_size(tauri::PhysicalSize::new(width, height));
    // Opening a section near the bottom of the screen moves the window up, not off it.
    if let Ok(at) = w.outer_position() {
        let lowest = area.position.y + area.size.height as i32 - height as i32;
        if at.y > lowest {
            let _ = w.set_position(tauri::PhysicalPosition::new(at.x, lowest));
        }
    }
    reveal(&w);
    wanted <= most
}

/// The overlay page reports its device pixel ratio, from which it learns the text scale.
#[tauri::command]
fn overlay_scale(app: AppHandle, ratio: f64) {
    overlay::set_pixel_ratio(&app, ratio);
}

/// Opens the system page that fixes a microphone problem: privacy or sound.
#[tauri::command]
fn open_system_settings(page: controller::ProblemFix) -> Result<(), String> {
    #[cfg(windows)]
    let (program, url) = (
        "explorer.exe",
        match page {
            controller::ProblemFix::Privacy => "ms-settings:privacy-microphone",
            controller::ProblemFix::Sound => "ms-settings:sound",
        },
    );
    #[cfg(target_os = "macos")]
    let (program, url) = (
        "/usr/bin/open",
        match page {
            controller::ProblemFix::Privacy => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            controller::ProblemFix::Sound => "x-apple.systempreferences:com.apple.preference.sound?input",
        },
    );
    std::process::Command::new(program).arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn open_dictionary_file(state: &AppState) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = std::process::Command::new("notepad.exe");
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg("-t");
        c
    };
    command
        .arg(state.shared.dict.path())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// None in a test run, because the entry belongs to the installed copy.
fn startup_entry(app: &AppHandle) -> Option<State<'_, AutoLaunchManager>> {
    (!settings::test_run()).then(|| app.autolaunch())
}

fn apply_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let Some(launcher) = startup_entry(app) else { return Ok(()) };
    let current = launcher.is_enabled().unwrap_or(false);
    let result = if enabled && !current {
        launcher.enable()
    } else if !enabled && current {
        launcher.disable()
    } else {
        Ok(())
    };
    result.map_err(|_| "Couldn't change the startup setting".to_string())
}

/// Only on first run: afterwards Windows' own startup switch is respected.
fn set_up_autostart(app: &AppHandle, first_run: bool, wanted: bool) {
    let Some(launcher) = startup_entry(app) else { return };
    if first_run {
        if apply_autostart(app, wanted).is_err() {
            app.state::<AppState>().shared.set_problem(
                controller::ProblemArea::Startup,
                "Couldn't turn on Start with Windows. Turn the switch on to try again.",
            );
        }
    } else if launcher.is_enabled().unwrap_or(false) {
        // Rewrites an entry made before AUTOSTART_ARG existed; leaves a disabled one alone.
        let _ = launcher.enable();
    }
}

const KEY_PAGE: &str = "https://aistudio.google.com/apikey";
/// Passed by the sign-in entry, so a launch by hand can be told apart.
const AUTOSTART_ARG: &str = "--autostart";

pub enum Tooltip {
    Ready,
    NoKey,
    Rejected,
}

fn tray_tooltip(state: Tooltip) -> &'static str {
    match state {
        Tooltip::Ready => "Dictate: hold Caps Lock to talk",
        Tooltip::NoKey => "Dictate: add your Gemini key in Settings",
        Tooltip::Rejected => "Dictate: replace your Gemini key in Settings",
    }
}

pub fn set_tray_tooltip(app: &AppHandle, state: Tooltip) {
    if let Some(tray) = app.tray_by_id("dictate") {
        let _ = tray.set_tooltip(Some(tray_tooltip(state)));
    }
}

pub fn refresh_tray_failed(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else { return };
    let count = recordings::list().len();
    let label = match count {
        0 | 1 => "Retry failed dictation".to_string(),
        n => format!("Retry failed dictation ({n})"),
    };
    let _ = state.retry_item.set_text(label);
    let _ = state.retry_item.set_enabled(count > 0);
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct KeySaved {
    message: &'static str,
    /// Gemini accepted it; false when the check couldn't reach Gemini.
    verified: bool,
}

enum KeyCheck {
    Works,
    Rejected,
    Unknown,
}

/// One cheap authenticated request, so a wrong key shows up now and not mid-dictation.
fn check_key(key: &str) -> KeyCheck {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(6)))
        .build()
        .into();
    match agent
        .get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1")
        .header("x-goog-api-key", key)
        .call()
    {
        Ok(_) => KeyCheck::Works,
        Err(ureq::Error::StatusCode(400 | 401 | 403)) => KeyCheck::Rejected,
        Err(_) => KeyCheck::Unknown,
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct SettingsView {
    settings: Settings,
    has_key: bool,
    #[cfg_attr(test, ts(type = "number"))]
    dictionary_terms: usize,
    sync: sync::SyncStatus,
    mac: bool,
    /// Why Settings was opened, if a dictation failed in a way only Settings can fix.
    problem: Option<controller::Problem>,
    /// Failed dictations saved on disk, newest first.
    failed_recordings: Vec<recordings::FailedRecording>,
}

#[tauri::command]
fn get_settings(app: AppHandle, state: State<AppState>) -> SettingsView {
    let mut settings = state.shared.settings.read().unwrap().clone();
    // Show what Windows or macOS will actually do at sign-in.
    if let Ok(enabled) = app.autolaunch().is_enabled() {
        settings.launch_at_login = enabled;
    }
    SettingsView {
        settings,
        has_key: state.shared.key.read().unwrap().is_some(),
        dictionary_terms: state.shared.dict.current().terms.len(),
        sync: sync::status(),
        mac: cfg!(target_os = "macos"),
        problem: state.shared.problem(),
        failed_recordings: recordings::list(),
    }
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<AppState>, settings: Settings) -> Result<(), String> {
    let previous = state.shared.settings.read().unwrap().clone();
    // Compare with what the OS actually does, which the user may have changed there.
    let effective = app.autolaunch().is_enabled().unwrap_or(previous.launch_at_login);
    let startup_changed = effective != settings.launch_at_login;
    if startup_changed {
        apply_autostart(&app, settings.launch_at_login).map_err(|_| {
            "Couldn't change the startup setting. Try again".to_string()
        })?;
        state.shared.clear_problem(controller::ProblemArea::Startup);
    }
    if settings::save(&settings).is_err() {
        if startup_changed {
            let _ = apply_autostart(&app, effective);
        }
        return Err("Couldn't save settings. Try again".into());
    }
    if previous.microphone != settings.microphone {
        state.audio.use_device(settings.microphone.clone());
        state.shared.clear_problem(controller::ProblemArea::Mic);
    }
    *state.shared.settings.write().unwrap() = settings;
    state.shared.invalidate_warm();
    Ok(())
}

/// Checks the key with Gemini, then saves it. Returns the line to show under the field.
#[tauri::command]
async fn set_api_key(app: AppHandle, state: State<'_, AppState>, key: String) -> Result<KeySaved, String> {
    let key = key.trim().to_string();
    if key.len() < 20 || key.contains(char::is_whitespace) {
        return Err("That doesn't look like a Gemini API key".into());
    }
    let check = {
        let key = key.clone();
        tauri::async_runtime::spawn_blocking(move || check_key(&key)).await.map_err(|e| e.to_string())?
    };
    let message = match check {
        KeyCheck::Rejected => return Err("Gemini rejected this key. Check it and paste it again".into()),
        KeyCheck::Works => "Key works. Close this window, then hold Caps Lock to talk",
        KeyCheck::Unknown => "Saved. Couldn't check it with Gemini right now",
    };
    settings::secret::write(settings::secret::GEMINI_KEY, &key).map_err(|_| "Couldn't save the key".to_string())?;
    *state.shared.key.write().unwrap() = Some(key);
    state.shared.invalidate_warm();
    state.shared.clear_problem(controller::ProblemArea::Key);
    set_tray_tooltip(&app, Tooltip::Ready);
    Ok(KeySaved { message, verified: matches!(check, KeyCheck::Works) })
}

#[tauri::command]
fn open_key_page() -> Result<(), String> {
    #[cfg(windows)]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("/usr/bin/open");
    command.arg(KEY_PAGE).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn close_settings(app: AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.close();
    }
}

#[tauri::command]
async fn list_microphones() -> Result<audio::Microphones, String> {
    tauri::async_runtime::spawn_blocking(audio::microphones).await.map_err(|e| e.to_string())
}

#[tauri::command]
fn open_dictionary(state: State<AppState>) -> Result<(), String> {
    open_dictionary_file(&state)
}

#[tauri::command]
async fn retry_failed_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<controller::RetryResult, String> {
    controller::retry_failed(app, state.shared.clone(), state.audio.clone(), id, false).await
}

#[tauri::command]
async fn discard_failed_recording(app: AppHandle, id: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || recordings::delete(&id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|_| "Couldn't discard recording".to_string())?;
    refresh_tray_failed(&app);
    Ok(())
}

#[tauri::command]
fn open_failed_recordings_dir() -> Result<(), String> {
    let dir = recordings::dir();
    #[cfg(windows)]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("/usr/bin/open");
    command.arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Keeps the blur under whatever the calling page draws. See glass.rs.
#[tauri::command]
fn place_glass(window: WebviewWindow, pane: Option<glass::Pane>, ms: u32, enter: bool) {
    if let (true, Some(pane)) = (window.label() == "overlay", pane) {
        overlay::set_pill(pane);
    }
    glass::place(&window, pane, ms, enter);
}

#[tauri::command]
fn overlay_config() -> overlay::Config {
    overlay::Config {
        hands_free_max_s: controller::HANDS_FREE_MAX.as_secs() as u32,
        warn_s: controller::CAP_WARNING.as_secs() as u32,
        silent: controller::SILENT,
    }
}

#[tauri::command]
fn overlay_action(state: State<AppState>, action: overlay::Action) {
    let event = match action {
        overlay::Action::Stop => controller::Event::Stop,
        overlay::Action::Cancel => controller::Event::Cancel,
    };
    let _ = state.events.send(event);
}

/// `dictate --import-key <file>` stores the Gemini key, and `--import-sync <file>`
/// the sync settings as {"url", "token"} JSON, without showing them anywhere.
fn import_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == "--import-key" || a == "--import-sync")?;
    let contents = args.get(i + 1).and_then(|path| std::fs::read_to_string(path).ok());
    let ok = match (args[i].as_str(), contents) {
        ("--import-key", Some(key)) => settings::secret::write(settings::secret::GEMINI_KEY, key.trim()).is_ok(),
        (_, Some(json)) => sync::import(&json).is_ok(),
        _ => false,
    };
    Some(if ok { 0 } else { 1 })
}

/// Panics abort the release build, so record them where they can be found.
fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let path = settings::data_dir().join("crash.log");
        if let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(path) {
            use std::io::Write;
            let _ = writeln!(file, "{info}\n{}", std::backtrace::Backtrace::force_capture());
        }
    }));
}

/// `dictate --selftest <key-file> <pcm-16k-mono-file>` streams a recording through the
/// same Gemini path a real dictation uses and prints the transcript and timing.
fn selftest_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == "--selftest")?;
    let (key_path, pcm_path) = (args.get(i + 1)?, args.get(i + 2)?);
    let key = std::fs::read_to_string(key_path).ok()?.trim().to_string();
    let bytes = std::fs::read(pcm_path).ok()?;
    let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().copied().map(i16::from_le_bytes).collect();
    let dict = dictionary::Store::new(settings::data_dir().join("dictionary.txt"));
    let cfg = stt::Config { key, smart: true, vocabulary: dict.current().vocabulary() };
    let runtime = tokio::runtime::Runtime::new().ok()?;
    let result = runtime.block_on(async move {
        let (audio_tx, audio_rx) = unbounded_channel();
        let (ctrl_tx, ctrl_rx) = unbounded_channel();
        let started = std::time::Instant::now();
        let session = tokio::spawn(stt::run_session(stt::connect(cfg), audio_rx, ctrl_rx, true));
        for chunk in samples.chunks(1_600) {
            let _ = audio_tx.send(chunk.to_vec());
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        drop(audio_tx);
        let released = std::time::Instant::now();
        let _ = ctrl_tx.send(stt::Ctrl::Finish);
        let text = session.await;
        (text, released.elapsed(), started.elapsed())
    });
    let (text, after_release, total) = result;
    match text {
        Ok(Ok(Some(text))) => {
            println!("ok: {} ms after release, {} ms total\n{text}", after_release.as_millis(), total.as_millis());
            Some(0)
        }
        other => {
            println!("failed: {other:?}");
            Some(1)
        }
    }
}

/// `dictate --read-around <out-file>` waits 3 s for you to click into a field, then
/// writes what a dictation would see around the cursor there, and how long it took.
fn read_around_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == "--read-around")?;
    let out = args.get(i + 1)?;
    std::thread::sleep(std::time::Duration::from_secs(3));
    let started = std::time::Instant::now();
    let target = paste::foreground();
    let around = paste::read_around().blocking_recv().ok().flatten();
    let ms = started.elapsed().as_millis();
    #[cfg(target_os = "macos")]
    let why = around.is_none().then(paste::diagnose);
    #[cfg(not(target_os = "macos"))]
    let why: Option<String> = None;
    let report = serde_json::json!({ "app": target.app, "ms": ms, "around": around, "why": why });
    Some(if std::fs::write(out, report.to_string()).is_ok() { 0 } else { 1 })
}

pub fn run() {
    install_crash_log();
    let _ = rustls::crypto::ring::default_provider().install_default();
    if let Some(code) = import_from_args().or_else(selftest_from_args).or_else(read_around_from_args) {
        std::process::exit(code);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_settings(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![AUTOSTART_ARG])))
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            set_api_key,
            open_key_page,
            close_settings,
            fit_settings,
            open_system_settings,
            list_microphones,
            open_dictionary,
            retry_failed_recording,
            discard_failed_recording,
            open_failed_recordings_dir,
            place_glass,
            overlay_scale,
            overlay_config,
            overlay_action
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let first_run = !settings::exists();
            let saved = settings::load();
            if first_run {
                let _ = settings::save(&saved);
            }
            let dict = dictionary::Store::new(settings::data_dir().join("dictionary.txt"));
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let key = settings::secret::read(settings::secret::GEMINI_KEY);
            let has_key = key.is_some();
            let shared = Arc::new(controller::Shared::new(saved.clone(), dict, key));

            let (events, rx) = unbounded_channel();
            let audio_events = events.clone();
            let audio = Arc::new(audio::Audio::spawn(saved.microphone.clone(), move |issue| match issue {
                audio::Issue::Lost(message) => {
                    let _ = audio_events.send(controller::Event::AudioError(message));
                }
                audio::Issue::Reopened(cause) => controller::log_mic_reopened(&cause),
            }));
            let key_events = events.clone();
            hotkey::start(move |key| {
                let _ = key_events.send(controller::Event::Key(key));
            });
            hotkey::ensure_caps_off();
            overlay::init(&handle);
            tauri::async_runtime::spawn(controller::run(handle.clone(), shared.clone(), audio.clone(), rx));
            sync::start(shared.clone());
            let copy_last_item = MenuItem::with_id(app, "copy_last", "Copy last dictation", true, None::<&str>)?;
            let failed_count = recordings::list().len();
            let retry_label = match failed_count {
                0 | 1 => "Retry failed dictation".to_string(),
                n => format!("Retry failed dictation ({n})"),
            };
            let retry_failed_item =
                MenuItem::with_id(app, "retry_failed", retry_label, failed_count > 0, None::<&str>)?;
            let settings_item = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
            let dictionary_item = MenuItem::with_id(app, "dictionary", "Edit dictionary", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit Dictate", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let separator_top = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(
                app,
                &[
                    &copy_last_item,
                    &retry_failed_item,
                    &separator_top,
                    &settings_item,
                    &dictionary_item,
                    &separator,
                    &quit_item,
                ],
            )?;
            app.manage(AppState { shared, events, audio, retry_item: retry_failed_item });
            set_up_autostart(&handle, first_run, saved.launch_at_login);
            #[cfg(windows)]
            let tray = {
                use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
                // At the size the tray draws it, because a scaled logo has blurred bars.
                let size = unsafe { GetSystemMetrics(SM_CXSMICON) } as u32;
                TrayIconBuilder::with_id("dictate")
                    .icon(tauri::image::Image::from_app_icon_resource(size)?)
                    .show_menu_on_left_click(false)
            };
            #[cfg(target_os = "macos")]
            let tray = TrayIconBuilder::with_id("dictate")
                .icon(tauri::include_image!("icons/tray.png"))
                .icon_as_template(true)
                .show_menu_on_left_click(true);
            tray.tooltip(tray_tooltip(if has_key { Tooltip::Ready } else { Tooltip::NoKey }))
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "copy_last" => {
                        let state = app.state::<AppState>();
                        let event = match controller::last_dictation() {
                            Some(text) if paste::copy(&text).is_ok() => {
                                controller::Event::Notice(format!("Copied. Press {} to paste", paste::MANUAL_PASTE))
                            }
                            Some(_) => controller::Event::Fail("Couldn't copy. Try again".into()),
                            None => controller::Event::Fail("Nothing dictated yet".into()),
                        };
                        let _ = state.events.send(event);
                    }
                    "retry_failed" => {
                        let state = app.state::<AppState>();
                        if let Some(newest) = recordings::list().into_iter().next() {
                            let app = app.clone();
                            let shared = state.shared.clone();
                            let audio = state.audio.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = controller::retry_failed(app, shared, audio, newest.id, true).await;
                            });
                        } else {
                            refresh_tray_failed(app);
                            let _ = state.events.send(controller::Event::Notice("No failed dictation to retry".into()));
                        }
                    }
                    "settings" => show_settings(app),
                    "dictionary" => {
                        let state = app.state::<AppState>();
                        if open_dictionary_file(&state).is_err() {
                            let _ = state.events.send(controller::Event::Fail("Couldn't open the dictionary".into()));
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    // A menu bar icon opens its menu on click; the Windows tray opens Settings.
                    if cfg!(target_os = "macos") {
                        return;
                    }
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_settings(tray.app_handle());
                    }
                })
                .build(app)?;

            // Started at sign-in: stay in the tray. Started by hand from Start or a
            // shortcut: show Settings, since the tray icon is often hidden.
            let at_sign_in = std::env::args().any(|a| a == AUTOSTART_ARG);
            if !has_key || !at_sign_in {
                show_settings(&handle);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start Dictate")
        .run(|_app, event| match event {
            RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
            RunEvent::Exit => hotkey::shutdown(),
            // Opened again from Finder, Spotlight or Launchpad while running.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => show_settings(_app),
            _ => {}
        });
}

#[cfg(test)]
mod ipc_contract {
    use ts_rs::TS;

    use crate::{audio, controller, glass, overlay, recordings, settings, sync, KeySaved, SettingsView};

    fn render_ipc_dts() -> String {
        let cfg = ts_rs::Config::default();
        let decls = [
            settings::Settings::decl(&cfg),
            controller::ProblemArea::decl(&cfg),
            controller::ProblemFix::decl(&cfg),
            controller::Problem::decl(&cfg),
            controller::RetryResult::decl(&cfg),
            recordings::FailedRecording::decl(&cfg),
            sync::SyncStatus::decl(&cfg),
            SettingsView::decl(&cfg),
            KeySaved::decl(&cfg),
            audio::Microphone::decl(&cfg),
            audio::Microphones::decl(&cfg),
            overlay::State::decl(&cfg),
            overlay::Tone::decl(&cfg),
            overlay::Action::decl(&cfg),
            overlay::View::decl(&cfg),
            overlay::Config::decl(&cfg),
            glass::Pane::decl(&cfg),
        ];

        let mut out = String::from(
            "// Generated from Rust IPC types by `DICTATE_UPDATE_IPC_TYPES=1 cargo test --manifest-path src-tauri/Cargo.toml ipc_types_match_committed`.\n\
             // Do not edit by hand.\n\n",
        );
        for decl in decls {
            out.push_str(&decl);
            out.push_str("\n\n");
        }
        out.push_str(
            r#"interface TauriCommands {
  get_settings: { args: undefined; result: SettingsView };
  save_settings: { args: { settings: Settings }; result: null };
  set_api_key: { args: { key: string }; result: KeySaved };
  open_key_page: { args: undefined; result: null };
  close_settings: { args: undefined; result: null };
  fit_settings: { args: { height: number; ratio: number }; result: boolean };
  open_system_settings: { args: { page: ProblemFix }; result: null };
  list_microphones: { args: undefined; result: Microphones };
  open_dictionary: { args: undefined; result: null };
  retry_failed_recording: { args: { id: string }; result: RetryResult };
  discard_failed_recording: { args: { id: string }; result: null };
  open_failed_recordings_dir: { args: undefined; result: null };
  place_glass: { args: { pane: GlassPane | null; ms: number; enter: boolean }; result: null };
  overlay_scale: { args: { ratio: number }; result: null };
  overlay_config: { args: undefined; result: OverlayConfig };
  overlay_action: { args: { action: OverlayAction }; result: null };
}

interface TauriEvents {
  overlay: OverlayView;
  level: number;
}

interface Window {
  __TAURI__: {
    core: {
      invoke<K extends keyof TauriCommands>(
        cmd: K,
        ...args: TauriCommands[K]["args"] extends undefined ? [] : [TauriCommands[K]["args"]]
      ): Promise<TauriCommands[K]["result"]>;
    };
    event: {
      listen<K extends keyof TauriEvents>(
        event: K,
        handler: (e: { payload: TauriEvents[K] }) => void,
      ): Promise<() => void>;
    };
  };
}
"#,
        );
        out
    }

    #[test]
    fn ipc_types_match_committed() {
        let generated = render_ipc_dts();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../types/ipc.d.ts");
        if std::env::var_os("DICTATE_UPDATE_IPC_TYPES").is_some() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create types dir");
            }
            std::fs::write(&path, &generated).expect("write types/ipc.d.ts");
            return;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert_eq!(
            committed, generated,
            "types/ipc.d.ts is out of date. Regenerate with:\n  DICTATE_UPDATE_IPC_TYPES=1 cargo test --manifest-path src-tauri/Cargo.toml ipc_types_match_committed"
        );
    }
}
