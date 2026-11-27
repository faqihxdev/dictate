# Dictate

Hold Caps Lock, speak and let go, and your words are typed into whatever app you're using. Transcription runs on Gemini 3.5 Transcribe Live. Works on Windows and macOS, and the dictionary syncs between your machines.

![The pill at the bottom of the screen: listening, finishing and pasted; hands-free, a word added to the dictionary, and an error](docs/pill-states.png)

| Keys | Action |
|---|---|
| Hold Caps Lock | Talk; release to paste |
| Double-tap Caps Lock | Hands-free; tap again to paste |
| Esc | Cancel |
| Ctrl + Caps Lock | Add the selected word to the dictionary |
| Shift + Caps Lock | Real caps lock |

Build with `pnpm tauri build` on Windows or `scripts/build-mac.sh` on a Mac, then add your Gemini API key in Settings from the tray or menu bar icon. On a Mac, also allow Dictate under Accessibility and Microphone when asked.
