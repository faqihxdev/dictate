# Dictate

Hold Caps Lock, speak and let go, and your words are typed into whatever app you're using. Transcription runs on Gemini 3.5 Transcribe Live. Windows only for now.

| Keys | Action |
|---|---|
| Hold Caps Lock | Talk; release to paste |
| Double-tap Caps Lock | Hands-free; tap again to paste |
| Esc | Cancel |
| Ctrl + Caps Lock | Add the selected word to the dictionary |
| Shift + Caps Lock | Real caps lock |

## Setup

1. Build with `pnpm install` and then `pnpm tauri build`, and run the installer in `src-tauri/target/release/bundle/nsis/`.
2. Paste a Gemini API key (from aistudio.google.com/apikey) into Settings. Open Settings from the tray icon.

The dictionary is at `%APPDATA%\Dictate\dictionary.txt`, one word per line. Write `spoken -> written` for a replacement.

Developer notes are in [AGENTS.md](AGENTS.md).
