# Dictate

A native Windows and macOS tray app for low-latency voice dictation, powered by Gemini Transcribe Live 1.

Dictate is a 2.4 MB bring-your-own-key desktop app, a good fit if you already have a Gemini subscription with API credits or a Google AI Studio key. It streams 16 kHz audio over a pre-warmed WebSocket, applies smart formatting and custom vocabulary, adapts to the text around your cursor, and pastes into whatever app has focus without taking focus.

[Checks](https://github.com/faqihxdev/dictate/actions/workflows/ci.yml)

![Dictate demo: hold Caps Lock to stream audio, then paste fitted text at the cursor without taking focus.](docs/images/dictate-demo.svg)

## Architecture

A single Rust and Tauri process owns the global keyboard hook, a dedicated `cpal` audio thread, and the dictation state machine. Audio streams in 100 ms chunks of 16 kHz mono PCM over a pre-warmed WebSocket to Gemini Transcribe Live 1. On release, Dictate reads the text around the cursor through Windows UI Automation or macOS Accessibility, adjusts spacing and capitalisation, pastes through the clipboard, and restores what was on the clipboard before. The floating pill runs in a non-activating overlay window, Settings opens on demand, and an optional background thread syncs `dictionary.txt` through a Cloudflare Worker Durable Object.

![Dictate architecture](docs/images/architecture.svg)

## Highlights

| Capability | Implementation |
| --- | --- |
| Push-to-talk and hands-free | Hold Caps Lock to dictate and paste on release, double-tap for hands-free up to 9 m 50 s, press Esc to cancel (two presses after 10 s), and hold Shift + Caps Lock for real caps lock. |
| Low-latency streaming | Pre-warms the Gemini Live WebSocket after each dictation (45 s TTL), keeps a 300 ms microphone pre-roll, streams 100 ms PCM chunks, and retries once automatically with the buffered audio if a connection drops. |
| Smart formatting and vocabulary | Runs Gemini Transcribe Live 1 in SMART or VERBATIM mode with up to 1,000 custom vocabulary terms (100 newest sent per session) and local `spoken -> written` replacements. Ctrl + Caps Lock adds the selected word to `dictionary.txt`. |
| Cursor-aware pasting | Reads text before and after the cursor while Gemini finishes, adding leading spaces, lowercasing mid-sentence continuations while keeping dictionary terms capitalised, and dropping trailing periods when a sentence continues. Terminals receive single-line text and `Ctrl+Shift+V` on Windows. |
| Non-activating overlay | A floating pill of dark glass, blurred natively by the window system, stays click-through except over the hands-free buttons and never steals window focus (`WS_EX_NOACTIVATE` on Windows, non-activating `NSPanel` on macOS). |
| Microphone recovery | Survives USB audio `Xrun` stutters, reopens the stream up to 3 times if a device resets mid-dictation, and catches a muted or dead microphone locally instead of waiting for a Gemini timeout. |
| Cross-machine dictionary sync | Optional Cloudflare Worker (`sync/`) merges `dictionary.txt` across machines using per-line timestamps and tombstones in SQLite Durable Objects. Dictation reads only the local file and never waits on sync. |
| Typed IPC and checks | Rust IPC structs and enums generate `types/ipc.d.ts`, strict `tsc` checks the plain-JS UI against it, and `pnpm check` runs `oxlint`, TypeScript, `vitest`, `clippy -D warnings`, and `cargo test`. |

### Overlay states

![Dictate overlay pill states: listening, finishing, pasted, hands-free, dictionary add, and errors.](docs/pill-states.png)

## Performance and cost

![Gemini Transcribe Live 1 compared with Gemini 3.5 Transcribe Live on accuracy, latency, and cost](docs/images/performance.svg)

Accuracy and post-speech latency come from the [Artificial Analysis Streaming STT leaderboard](https://artificialanalysis.ai/speech-to-text/streaming) (December 2026) and the [Gemini Transcribe 1 evaluation report](https://storage.googleapis.com/deepmind-media/gemini/gemini_transcribe_1_model_evaluation.pdf); pricing comes from [Google AI Studio](https://aistudio.google.com/docs/pricing#gemini-transcribe-live-1). Moving from Gemini 3.5 Transcribe Live to Gemini Transcribe Live 1 cuts overall streaming WER from 4.00% to 2.58% (1.68% on short AA-AgentTalk utterances), improves background-speech robustness on SVQ from 14.39% to 11.88%, lowers post-speech finalisation from 395 ms to 330 ms, and drops token rates by 29%.

Paid-tier billing is $2.50 per 1M audio input tokens and $15.00 per 1M text output tokens, or roughly $0.0064 per minute ($0.38 per hour). At 200 minutes of dictation a month, API usage costs about $1.05 to $1.30. Google AI Studio also offers a free tier at 50,000 TPM (Google may use free-tier audio to improve products; paid-tier data is not used). Every dictation logs `release_to_text_ms` and `release_to_paste_ms` to `history.jsonl` in the app's data folder so you can measure real latency on your own hardware.

## Setup

Requires Rust stable, Node.js 22+, and pnpm 11.1.1.

### Windows

```powershell
pnpm install --frozen-lockfile
pnpm tauri build
src-tauri\target\release\bundle\nsis\Dictate_0.1.0_x64-setup.exe /S /NS
```

`/S /NS` installs silently without creating a desktop shortcut while keeping the Start Menu entry. Open Settings from the tray icon and paste your Gemini API key, which is stored in Windows Credential Manager.

### macOS

```zsh
python3 scripts/mac_signing_pass.py | scripts/build-mac.sh
```

`scripts/build-mac.sh` builds the `.app` bundle, signs it with a local self-signed identity so macOS keeps Microphone and Accessibility permissions across rebuilds, installs it to `/Applications/Dictate.app`, and launches it. Grant Microphone and Accessibility permissions when prompted, then add your Gemini API key in Settings from the menu bar icon.

### Shortcuts

| Keys | Action |
| --- | --- |
| Hold Caps Lock | Talk, release to paste |
| Double-tap Caps Lock | Hands-free mode, tap again (or click Stop) to paste |
| Esc | Cancel (press twice after 10 s of hands-free audio) |
| Ctrl + Caps Lock | Add the selected word or phrase to the dictionary |
| Shift + Caps Lock | Real caps lock |

### Dictionary and optional sync

- `dictionary.txt` lives in `%APPDATA%\Dictate` on Windows and `~/Library/Application Support/Dictate` on macOS. Add one term per line for Gemini custom vocabulary, or write `spoken -> written` for post-transcription replacements.
- To sync `dictionary.txt` across machines, deploy `sync/` to Cloudflare Workers, set the `TOKEN_HASH` secret (SHA-256 hex digest of your bearer token), and import the sync URL and token on each machine with `dictate --import-sync <json-file>`.
- `dictate --import-key <file>` stores a Gemini API key from the command line, `dictate --selftest <key-file> <16k-mono-pcm>` tests the live transcription pipeline directly, and `dictate --read-around <out-file>` inspects what Dictate can read around the cursor in a focused app after 3 seconds.

## Development

```powershell
git config core.hooksPath .githooks
pnpm install --frozen-lockfile
pnpm --dir sync install --frozen-lockfile
pnpm check
```

`pnpm check` runs `oxlint` (including `import/no-cycle`), strict `tsc --noEmit` on `ui/`, `pnpm --dir sync check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` (including `ipc_types_match_committed`). After changing a Rust IPC struct or enum, regenerate `types/ipc.d.ts`:

```powershell
$env:DICTATE_UPDATE_IPC_TYPES = "1"
cargo test --manifest-path src-tauri/Cargo.toml ipc_types_match_committed
```

CI runs `pnpm check` on both `windows-latest` and `macos-latest`. Keep personal data (`data/`, recordings, API keys, sync tokens) out of Git.

## Scope

Dictate targets Windows 11 and macOS 13+; Linux is not implemented. On macOS, Caps Lock only reports lock-toggle state, so Dictate remaps Caps Lock to F18 through `hidutil` while running and restores it on exit.

Audio streams to Google's Gemini Live API; dictionary files, settings, and local history stay on your machine unless you deploy the optional `sync/` Worker. Apps that do not expose text through UI Automation or Accessibility receive the transcript without cursor fitting. Elevated Windows apps and windows that lose focus before transcription finishes receive the transcript on the clipboard instead of simulated paste keys. Hands-free recordings stop and paste automatically at 9 minutes 50 seconds to stay under Gemini Live's 10-minute session cap.
