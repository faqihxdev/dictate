# <img src="ui/logo/48.png" width="24" height="24" alt="" /> Dictate

Hold Caps Lock, speak, and let go. Your words are typed where your cursor is, in whatever app you're using.

A tray app for Windows 11 and macOS 13 or later. Your voice goes straight to Google's Gemini with your own API key, and settings, dictionary and history stay on your computer.  
[Demo](#demo) · [Architecture](#architecture) · [Highlights](#engineering-highlights) · [Quick start](#quick-start) · [Checks](.github/workflows/ci.yml)

<a id="demo"></a>

<img alt="Dictate demo. Holding Caps Lock shows a small pill with a level meter. On release, the spoken words paste into the middle of a sentence with matching case and punctuation. A double tap records hands-free into a terminal, and Ctrl + Caps Lock adds the selected name to the dictionary." src="docs/images/demo.webp" />

## Architecture

One Rust process listens for Caps Lock, records the microphone and streams it to Gemini over a WebSocket. When you let go, it fits the transcript to the text around your cursor and pastes it, but only into the window you let go in. Audio goes only to Gemini, and only the dictionary can sync, through a Worker you deploy yourself.

<img alt="Dictate architecture. Caps Lock drives the controller, which updates the pill and Settings. Microphone audio goes through a live session to Gemini over a WebSocket, and the transcript comes back. Dictate applies the dictionary, fits the text to what surrounds the cursor and pastes it into the focused app, or leaves it on the clipboard if focus moved. The dictionary can sync through an optional Cloudflare Worker." src="docs/images/architecture.svg" />

## Engineering highlights

| Area | Implementation |
| --- | --- |
| **Short wait** | After each dictation the [controller](src-tauri/src/controller.rs) opens the next WebSocket, which stays ready for 45 s, and the [microphone](src-tauri/src/audio.rs) stays open for 30 s. A dictation that starts in that time skips both setups and includes the 300 ms before the key press. |
| **Fitted text** | [fit.rs](src-tauri/src/fit.rs) reads 40 characters before the cursor and 3 after it while Gemini finishes. It adds the missing space, lowercases a continued sentence unless the first word is a name it knows, and drops a full stop that doesn't belong. |
| **Safe paste** | [paste](src-tauri/src/paste/mod.rs) checks that the window you let go in still has focus. If it doesn't, the text stays on the clipboard. After a paste, the clipboard gets its earlier text or image back. |
| **No lost speech** | A dropped connection or timeout is [retried once](src-tauri/src/controller.rs) through Gemini's non-live model, because the live one rejects audio sent faster than real time. If that fails too, the recording is saved, and you can retry it from the tray. |
| **Typed UI boundary** | The Rust types generate [types/ipc.d.ts](types/ipc.d.ts), and strict TypeScript checks the plain JavaScript UI against it. A test fails when the two differ, on Windows and macOS in [CI](.github/workflows/ci.yml). |

## Quick start

Needs **Windows 11**, **Rust stable**, **Node.js 22+**, **pnpm 11** and a [Gemini API key](https://aistudio.google.com/apikey). For a Mac, see [Install on macOS](#install-on-macos).

```powershell
pnpm install --frozen-lockfile
pnpm tauri build
src-tauri\target\release\bundle\nsis\Dictate_0.1.0_x64-setup.exe
```

Open **Settings** from the tray icon and paste your key. Then hold **Caps Lock** in any text field and talk. Dictate transcribes English.

<a id="install-on-macos"></a>

<details>
<summary><strong>Install on macOS</strong>: build, permissions and signing</summary>

```zsh
pnpm install --frozen-lockfile
pnpm tauri build --bundles app
cp -R src-tauri/target/release/bundle/macos/Dictate.app /Applications/
```

Open Dictate, allow **Microphone** and **Accessibility** when macOS asks, and paste your key in **Settings** from the menu bar icon.

macOS asks for both permissions again after every rebuild unless the app keeps the same signature. [scripts/build-mac.sh](scripts/build-mac.sh) builds, signs, installs and starts Dictate with a self-signed code signing certificate named `Dictate Local Signing`. Create it once in a keychain at `~/Library/Keychains/dictate-signing.keychain-db`, then pipe that keychain's password into the script.

</details>

<details>
<summary><strong>Shortcuts</strong>: talk, hands-free, cancel and dictionary</summary>

| Keys | Action |
| --- | --- |
| Hold Caps Lock | Talk, then let go to paste |
| Double-tap Caps Lock | Talk hands-free, then tap again or click Stop to paste |
| Esc | Cancel. After 10 s of hands-free, press it twice. |
| Ctrl + Caps Lock | Add the selected word or phrase to the dictionary |
| Shift + Caps Lock | The normal Caps Lock |

<img alt="The pill in six states: listening, finishing, pasted, hands-free with a timer and stop button, a word added to the dictionary, and an error." src="docs/images/pill-states.webp" />

</details>

<details>
<summary><strong>Dictionary and sync</strong>: names, replacements and a second computer</summary>

`dictionary.txt` is in `%APPDATA%\Dictate` on Windows and `~/Library/Application Support/Dictate` on macOS. Each line is one of these:

- A word or phrase, such as `TypeScript`. Gemini gets the 100 newest ones, so it spells them right.
- A replacement, such as `btw -> by the way`, which Dictate applies to the transcript.

To share the file between computers, deploy the Cloudflare Worker in [sync/](sync/). It merges the files line by line and keeps the newest change to each line. Dictation reads the local file and never waits for it.

1. Put your own domain in `routes` in [sync/wrangler.jsonc](sync/wrangler.jsonc).
2. Run `pnpm --dir sync install --frozen-lockfile`, then `pnpm --dir sync run deploy`.
3. Choose a random token of at least 32 characters, and store its SHA-256 hex as the Worker secret `TOKEN_HASH`.
4. On each computer, run `dictate --import-sync <file>` with a JSON file that holds the `url` and `token`, then delete the file.

</details>

<details>
<summary><strong>Limits and privacy</strong>: what is sent, stored and not supported</summary>

- **Sent.** Your audio and up to 100 dictionary words go to Google. On the free tier, Google may use them to improve its products. The text around your cursor never leaves your computer.
- **Stored.** Every transcript is added to `history.jsonl`, and up to 10 failed recordings are kept until you retry or discard them. The API key is in Windows Credential Manager, or on macOS in a file that only your account can read.
- **Apps that hide their text.** If an app doesn't share its text through UI Automation or Accessibility, the transcript is pasted as Gemini wrote it.
- **Terminals.** They get the text on a single line, which you can turn off in Settings, and Ctrl + Shift + V on Windows.
- **Administrator apps.** Windows blocks simulated keys there, so the text goes to the clipboard.
- **Long recordings.** Hands-free stops and pastes at 9 minutes 50 seconds, because Gemini ends live sessions at 10 minutes.
- **Caps Lock on macOS.** Dictate maps the key to F18 while it runs and restores it when it quits.

</details>

<details>
<summary><strong>Model and cost</strong>: about $0.38 per hour of speech</summary>

Dictate uses Gemini Transcribe Live 1. The chart compares it with Gemini 3.5 Transcribe Live.

<img alt="Gemini Transcribe Live 1 compared with Gemini 3.5 Transcribe Live. Streaming word error rate falls from 4.00% to 2.58%, latency after speech from 395 to 330 ms, and cost per 1,000 minutes from $9.00 to $6.40." src="docs/images/performance.svg" />

Accuracy and latency are from the [Artificial Analysis streaming leaderboard](https://artificialanalysis.ai/speech-to-text/streaming) in December 2026 and Google's [evaluation report](https://storage.googleapis.com/deepmind-media/gemini/gemini_transcribe_1_model_evaluation.pdf). The [paid tier](https://aistudio.google.com/docs/pricing#gemini-transcribe-live-1) costs $2.50 per million audio input tokens and $15.00 per million text output tokens, or about $0.0064 per minute. The free tier allows 50,000 tokens per minute.

The latency in the chart is the model's own. For the full wait on your computer, read `release_to_paste_ms` in `history.jsonl`.

</details>

<details>
<summary><strong>Development</strong>: checks, generated types and test commands</summary>

```powershell
git config core.hooksPath .githooks
pnpm install --frozen-lockfile
pnpm --dir sync install --frozen-lockfile
pnpm check
```

`pnpm check` runs oxlint, TypeScript, the sync Worker's tests, Clippy and the Rust tests. The commit hook runs it too. After you change a Rust type that the UI uses, generate `types/ipc.d.ts` again:

```powershell
$env:DICTATE_UPDATE_IPC_TYPES = "1"
cargo test --manifest-path src-tauri/Cargo.toml ipc_types_match_committed
```

| Command | What it does |
| --- | --- |
| `dictate --import-key <file>` | Saves a Gemini API key from a file |
| `dictate --selftest <key-file> <audio.pcm>` | Transcribes a recording (16 kHz mono PCM) without the keyboard |
| `dictate --read-around <out-file>` | Waits 3 s, then writes the text it can read around the cursor in the focused app |
| `node docs/images/demo.mjs` | Records the demo above from the real pill page |

[AGENTS.md](AGENTS.md) covers running a test copy beside an installed one, and [DESIGN.md](DESIGN.md) records the UI decisions.

</details>

## License

[MIT](LICENSE)
