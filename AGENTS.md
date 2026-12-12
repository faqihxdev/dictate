# Dictate: agent notes

Windows and macOS tray app for push-to-talk dictation: hold Caps Lock, speak, release, and the transcript from Gemini Transcribe Live 1 is pasted into the focused app. Latency matters most; measure changes against `history.jsonl` in the app's data folder (target under 500 ms from release to paste).

## Non-obvious constraints

- Gemini Live sends JSON in binary frames and closes idle sessions after about 60 s. Sessions cap at 10 min.
- rustls needs its `ring` provider installed at startup, or the first connection panics.
- The overlay must never take focus, or text pastes into the wrong window.
- The keyboard hook ignores injected keys. `dictate.exe --selftest <key-file> <16 kHz mono pcm>` tests the transcription path without one.
- Keep personal data out of Git: dictionary words, recordings, `data/`.

2026-11-27

- macOS only reports Caps Lock as a lock toggle, so while Dictate runs it remaps Caps Lock to F18 with `hidutil` and restores it on quit.
- Build the Mac app on the Mac: pipe `python scripts/mac_signing_pass.py` from the PC into `scripts/build-mac.sh`. Its self-signed identity keeps the Mac's Microphone and Accessibility grants across rebuilds; an ad-hoc signature loses them.
- Failed dictations are logged to `errors.jsonl` in the data folder. Gemini never ends a turn of pure silence, so a dead microphone used to show up as a timeout; the controller now catches it first.
- To drive the hotkey from a script on Windows, start Dictate with `DICTATE_TEST_KEYS=1` and send keys with `SendInput` and `dwExtraInfo = 0x44494354`. Other injected keys stay ignored. Cancel with Esc so nothing is pasted.
- Never call tao's `set_ignore_cursor_events` on the overlay after startup on Windows. The overlay is shown with raw `SetWindowPos`, so tao thinks it is hidden and hides it again. Use `overlay::platform::click_through`.
- `DESIGN.md` holds the target feel and settled UI decisions.
- `sync/` is a Cloudflare Worker at dictate.utf.sh that merges dictionary.txt between machines. Dictation never waits on it. Each machine gets its token with `dictate --import-sync <file>`.

2026-11-29

- Install a Windows build with `Dictate_0.1.0_x64-setup.exe /S /NS`. Without `/NS` the installer puts a shortcut on the owner's desktop, which they don't want; the Start Menu entry stays either way.
- `dictate --read-around <out-file>` waits 3 s, then writes what a dictation would read around the cursor in the focused field. Use it to check a new app; null means that app doesn't share its text.
- To recreate a stuttering microphone, suspend `dictate.exe` for 1.5 s with `NtSuspendProcess` during a test-key dictation; cpal then raises Xrun. Don't test with `pnputil /disable-device` on a mic in use: Windows defers it to the next reboot.

2026-12-11

- Run `pnpm check` before committing; `.githooks/pre-commit` runs it too (`git config core.hooksPath .githooks` after cloning).

2026-12-12

- Gemini Live rejects faster-than-real-time audio replay (`Input stream rate exceeded`), so automatic retries and failed-recording recovery use `models/gemini-transcribe-1:generateContent` (inline WAV up to 1.5 MB, Files API raw upload above that). Failed recordings are saved as WAVs in `<data_dir>/failed/`.
