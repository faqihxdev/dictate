# Dictate: agent notes

Windows tray app: hold Caps Lock, speak, release, and Gemini Transcribe Live's text is pasted into the focused app. Tauri 2 + Rust, with plain HTML/JS UI (no bundler). macOS is not implemented; the Rust code uses Windows APIs directly.

## Layout

`src-tauri/src/`
- `lib.rs`: setup, tray, settings commands, crash log, `--import-key`, `--selftest`
- `controller.rs`: state machine (hold, double-tap hands-free, Esc), paste, history log
- `hotkey.rs`: `WH_KEYBOARD_LL` hook. Swallows Caps Lock; Shift+Caps is real caps lock, Ctrl+Caps adds the selection to the dictionary, Esc is captured only while recording
- `audio.rs`: cpal capture to 16 kHz mono i16, 300 ms pre-roll. Opens on press, closes 30 s after last use
- `stt.rs`: Gemini Live WebSocket client in push-to-talk mode (`activityStart`, PCM, `activityEnd`)
- `paste.rs`: clipboard + `SendInput`, then restores the clipboard. Terminals get Ctrl+Shift+V; elevated targets get copy only
- `overlay.rs`: the pill window. It must never activate (`WS_EX_NOACTIVATE`, `SWP_NOACTIVATE`)
- `dictionary.rs`, `settings.rs` (JSON settings; API key in Credential Manager), `sounds.rs`

`ui/` holds the overlay and settings pages. They use `window.__TAURI__`; the CSP forbids inline scripts. `spikes/` holds Python experiments (latency, idle timeout, Wispr export) and is not shipped.

## Gemini Live facts (measured)

- Replies arrive as binary frames, so parse both Text and Binary.
- Idle sessions close after about 60 s. Connect on key press; a warm connection is reused for up to 45 s.
- Sessions cap at 10 min, so hands-free stops at 9:50.
- `customVocabulary` takes up to 1,000 terms, best at about 100. The newest 100 dictionary terms are sent.
- rustls needs the `ring` provider installed at startup, or the first connect panics.
- Release to paste is about 570–630 ms in real use. The Wispr Flow baseline median is 485 ms.

## Runtime data

`%APPDATA%\Dictate` holds:
- `settings.json`
- `dictionary.txt`: each line is a `term` or `spoken -> written`
- `history.jsonl`: timings and text
- `crash.log`

The API key is in Credential Manager under the target `Dictate/GeminiApiKey`.

## Commands

- Checks, in `src-tauri`: `cargo test --lib` and `cargo clippy`
- Installer: `pnpm tauri build` puts it in `src-tauri/target/release/bundle/nsis/`
- Install: stop `dictate.exe`, then run the installer with `/S`. It installs per user to `%LOCALAPPDATA%\Dictate`
- End-to-end test without a keyboard: `dictate.exe --selftest <key-file> <16 kHz mono s16le .pcm>`. Make the PCM with ffmpeg; `spikes/clips` has a sample
- Store a key: `dictate.exe --import-key <file>`

## Gotchas

- The hook ignores injected keys, so testing Caps Lock needs a person. Use `--selftest` for the network path.
- The settings window is created on demand and destroyed on close. Its browser args must match the overlay's in `tauri.conf.json`, so both share one WebView2 engine.
- Personal data stays out of Git: dictionary words, email, recordings and `data/`.
