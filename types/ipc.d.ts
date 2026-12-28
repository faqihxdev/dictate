// Generated from Rust IPC types by `DICTATE_UPDATE_IPC_TYPES=1 cargo test --manifest-path src-tauri/Cargo.toml ipc_types_match_committed`.
// Do not edit by hand.

type Settings = { sounds: boolean, single_line_terminals: boolean, smart_formatting: boolean, launch_at_login: boolean, 
/**
 * A cpal device id; None follows the system default microphone.
 */
microphone: string | null, 
/**
 * Its name, to show while it is unplugged.
 */
microphone_name: string | null, };

type ProblemArea = "key" | "mic" | "startup";

type ProblemFix = "privacy" | "sound";

type Problem = { 
/**
 * The Settings section this problem belongs to.
 */
area: ProblemArea, text: string, 
/**
 * The system settings page that fixes it.
 */
fix: ProblemFix | null, };

type RetryResult = { words: number, message: string, };

type FailedRecording = { id: string, ts_ms: number, duration_ms: number, };

type SyncStatus = { active: boolean, label: string, };

type SettingsView = { settings: Settings, has_key: boolean, dictionary_terms: number, sync: SyncStatus, mac: boolean, 
/**
 * Why Settings was opened, if a dictation failed in a way only Settings can fix.
 */
problem: Problem | null, 
/**
 * Failed dictations saved on disk, newest first.
 */
failed_recordings: Array<FailedRecording>, };

type KeySaved = { message: string, 
/**
 * Gemini accepted it; false when the check couldn't reach Gemini.
 */
verified: boolean, };

type Microphone = { id: string, name: string, };

type Microphones = { default: string | null, devices: Array<Microphone>, };

type OverlayState = "listening" | "handsfree" | "finishing" | "done" | "info" | "hidden";

type OverlayTone = "ok" | "error";

type OverlayAction = "stop" | "cancel";

type OverlayView = { state: OverlayState, text?: string, 
/**
 * "ok" or "error": a check or "!" beside the text.
 */
tone?: OverlayTone, };

type OverlayConfig = { hands_free_max_s: number, warn_s: number, silent: number, };

type GlassPane = { x: number, y: number, width: number, height: number, radius: number, };

interface TauriCommands {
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
