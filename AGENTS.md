# Dictate

Windows and macOS tray app for push-to-talk dictation: hold Caps Lock, speak, release, and the transcript from Gemini Transcribe Live 1 is pasted into the focused app. The owner's own tool, public on GitHub, used many times an hour on a Windows 11 PC and a MacBook Air. Latency matters most: under 500 ms from release to paste, measured in `history.jsonl` in the app's data folder.

## Run

- Setup: `pnpm install --frozen-lockfile`, `pnpm --dir sync install --frozen-lockfile`, `git config core.hooksPath .githooks`.
- The owner's installed copy is always running. Leave it and its data folder alone, and run a test copy beside it:

  ```powershell
  $env:TAURI_CONFIG = '{"productName":"Dictate Dev","identifier":"app.dictate.dev"}'
  cargo build --manifest-path src-tauri/Cargo.toml
  $env:APPDATA = "<scratch folder>"; $env:DICTATE_TEST_KEYS = "1"; src-tauri\target\debug\dictate.exe
  ```

  On the Mac, set `HOME` instead of `APPDATA`. `DICTATE_TEST_KEYS=1` ignores the real keyboard, skips sync, leaves the startup entry alone and never takes focus.
- On Windows the copies share the saved API key, so never save one from a test copy.

## Check

- `pnpm check`: lint and types for `ui/`, the sync worker's tests, clippy and the Rust tests. The pre-commit hook runs it.
- While working on `ui/`: `pnpm exec tsc --noEmit -p tsconfig.ui.json`.
- Baseline: `types/ipc.d.ts`, generated from the Rust types. README's Development section has the command.

## Prove

No script yet. Drive a test copy with marked keys (below), look at the pill and Settings over a white and a coloured window on both systems, and compare `release_to_paste_ms` in `history.jsonl`.

## Ship

- Straight to `master` with `pnpm check` passing. CI then runs it on Windows and macOS, with the newest stable Rust.
- Not released: the version stays 0.1.0.
- Deploy means installing on both of the owner's machines. Windows: `pnpm tauri build`, then `src-tauri\target\release\bundle\nsis\Dictate_0.1.0_x64-setup.exe /S /NS`. Without `/NS` it puts a shortcut on the desktop, which the owner doesn't want. Mac: see below. Roll back by installing a build of the commit before.
- `sync/` deploys on its own with `pnpm --dir sync run deploy`.
- Watch: `errors.jsonl` (failed dictations) and `history.jsonl` in the data folder.

## Exceptions

- B9, changes go straight to `master` although the repo has a remote: one person maintains and uses it, and the hook runs the full check on every commit. Revisit when someone else contributes. (2026-12-28)

## Non-obvious constraints

- Gemini Live sends JSON in binary frames and closes idle sessions after about 60 s. Sessions cap at 10 min.
- Gemini Live rejects audio replayed faster than real time (`Input stream rate exceeded`), so automatic retries and failed-recording recovery use `models/gemini-transcribe-1:generateContent` (inline WAV up to 1.5 MB, Files API raw upload above that).
- Gemini never ends a turn of pure silence, so a dead microphone used to show up as a timeout. The controller now catches it first.
- rustls needs its `ring` provider installed at startup, or the first connection panics.
- The overlay must never take focus, or text pastes into the wrong window.
- Never call tao's `set_ignore_cursor_events` on the overlay after startup on Windows. The overlay is shown with raw `SetWindowPos`, so tao thinks it is hidden and hides it again. Use `overlay::platform::click_through`.
- macOS only reports Caps Lock as a lock toggle, so while Dictate runs it remaps Caps Lock to F18 with `hidutil` and restores it on quit.
- `sync/` is a Cloudflare Worker at dictate.utf.sh that merges dictionary.txt between machines. Dictation never waits on it. Each machine gets its token with `dictate --import-sync <file>`.
- `DESIGN.md` holds the target feel and settled UI decisions.
- Keep personal data out of Git: dictionary words, recordings, `data/`.

## Build and test notes

- Build the Mac app on the Mac: pipe `python scripts/mac_signing_pass.py` from the PC into `scripts/build-mac.sh`. Its self-signed identity keeps the Mac's Microphone and Accessibility grants across rebuilds; an ad-hoc signature loses them.
- To drive the hotkey from a script on Windows, send keys to a test copy with `SendInput` and `dwExtraInfo = 0x44494354`. Cancel with Esc so nothing is pasted. On the Mac a test copy has no hotkey.
- `dictate --selftest <key-file> <16 kHz mono pcm>` tests the transcription path without a keyboard.
- `dictate --read-around <out-file>` waits 3 s, then writes what a dictation would read around the cursor in the focused field. Use it to check a new app; null means that app doesn't share its text.
- To recreate a stuttering microphone, suspend `dictate.exe` for 1.5 s with `NtSuspendProcess` during a test-key dictation; cpal then raises Xrun. Don't test with `pnputil /disable-device` on a mic in use: Windows defers it to the next reboot.
- The logo is drawn by `uv run scripts/make_icons.py`, each small size on whole pixels, so change it there and not in the PNGs.
