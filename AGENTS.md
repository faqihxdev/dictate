# Dictate: agent notes

Windows tray app that replaces Wispr Flow: hold Caps Lock, speak, release, and the transcript from Gemini 3.5 Transcribe Live is pasted into the focused app. Latency matters most. The Wispr baseline was 485 ms from release to paste, so measure changes against `history.jsonl` in the app's data folder.

## Non-obvious constraints

- Gemini Live sends JSON in binary frames and closes idle sessions after about 60 s. Sessions cap at 10 min.
- rustls needs its `ring` provider installed at startup, or the first connection panics.
- The overlay must never take focus, or text pastes into the wrong window.
- The keyboard hook ignores injected keys, so a person has to test Caps Lock. `dictate.exe --selftest <key-file> <16 kHz mono pcm>` tests the transcription path without one.
- Keep personal data out of Git: dictionary words, recordings, `data/`.
