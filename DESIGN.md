# Dictate design notes

2026-12-28

## Target feel

Quiet and nearly invisible: a small pill of dark glass that appears while you talk and disappears after the paste, and a compact Settings panel you rarely open. Monochrome only: white and greys on dark glass, so any colour comes from the desktop behind it. It should feel like part of the operating system, not an app asking for attention.

The owner dictates many times an hour on Windows 11 at 150% scale and on a MacBook Air. Speed and staying out of the way matter more than discoverability.

## Settled decisions

- **Monochrome.** No accent colour. State is shown by shape, motion and text, not hue.
- **Both windows are dark glass.** The look follows shadcn/ui preset b1VlIttK: Inter, round controls, neutral greys and translucent menus. The system blurs the desktop and the page tints it, darker than the preset so grey text keeps 4.5:1 over a white page. With the system's transparency effects off, both are solid.
- **The blur never shows outside the tint**, where it looks like a pale flash. It grows only once the page has drawn its change and shrinks at once. The pill fades in place for the same reason.
- **The overlay never takes focus.** Text must paste into the app the user was in. Its buttons appear only in hands-free mode, where the mouse is free.
- **Overlay position.** Bottom centre of the main screen, in a 288×56 transparent window.
- **Fixed hotkeys.** Caps Lock based, with no rebinding UI. Settings lists them for reference.
- **Settings is one small frameless window**, created on demand and destroyed on close, so only the overlay stays in memory. It takes its content's height.
- **Messages fit the pill.** Every flash is one short sentence with a next step, about 36 characters at most. Dictionary terms are shortened in messages. Errors that only Settings can fix open Settings.
- **Failures are audible.** A falling double tick plays with every error message when Sounds is on.
- **The level meter keeps moving under reduced motion.** It is the only sign the microphone hears you, so it isn't decoration.
- **The start tick plays at once**, before the microphone has opened. Starting feels instant; if the microphone then fails, the error tick and message follow.
- **A dropped connection or timeout is retried once, automatically**, using the non-realtime batch model (`gemini-transcribe-1`) so long recordings never hit the live stream's pacing limit. A transcript that pasted nowhere, as when no text field had focus, is one tray click away: "Copy last dictation" copies the newest one from the history log.
- **The logo is white bars with no tile**, lit like a ridge. Small sizes are drawn one by one on whole pixels, with a faint dark edge that keeps them visible on a light taskbar. The Mac's app icon alone has a dark tile, because macOS 26 puts a light grey one behind a bare mark. The Mac's menu bar uses the same bars as a template image.
- **Errors look different without colour.** Error flashes carry a white "!" disc, successes a check, neutral notices nothing.
- **A newer recording owns the pill.** If an older dictation finishes while you are recording again, its text is still pasted or copied and logged, but its message isn't shown over the active recording.
- **The overlay stays one size.** It is a fixed 288×56 window; long or enlarged text ends in an ellipsis rather than growing the pill onto a second line.
- **Problems Settings can fix are shown there.** A rejected key or a microphone failure is remembered and shown in its Settings section, with a button to the system page that fixes it, until the key or microphone changes or a dictation succeeds. With a known-rejected key, Caps Lock opens Settings instead of recording.
- **A short recording without speech ends like a cancel.** Under 2 s with no words, the pill closes with the cancel tick about a second after release. Gemini reports no speech by ending voice activity without a transcript. Longer ones say "Didn't catch that".
- **Dictation fits the text around the cursor.** Read at release, while Gemini finishes, so it adds no wait. After a word it starts with a space; mid-sentence it starts in lowercase, unless the first word is "I", has other capitals or is a dictionary term; with the sentence carrying on after the cursor it drops the final full stop. Where an app doesn't share its text, and in terminals, the transcript pastes as Gemini wrote it.
- **A quick tap is never transcribed.** A press under 250 ms is the first half of a double tap; if no second tap follows it is discarded silently, even if it caught a sound.
- **Overlapping dictations paste in the order they finish.** Holding a slow result back to keep order would delay every paste behind it.
- **The pill is compact in every state.** Hands-free is as wide as its content; the countdown reads "−0:14" so it is as wide as the timer and the stop button stays put.
- **Text is optically centred.** Pill text is trimmed to cap height (`text-box`) so the letters, not the font's line box, sit in the middle.
- **Failed recordings are kept until recovered or discarded.** When a dictation still fails after the automatic retry (or the key is rejected), the audio is saved as a WAV in `<data_dir>/failed/` (up to 10 kept) and any partial live transcript is copied to the clipboard. Saved recordings can be retried from the tray ("Retry failed dictation") or Settings, which only shows a "Failed recordings" section when at least one is waiting.
- **Discarding a long hands-free recording takes two presses.** After 10 s, the first Esc or × shows "Esc again to discard" for 2.5 s; the second press discards.
- **Settings is folded.** A saved key is one row with a Replace button, descriptions are tooltips and the shortcuts open on a click. A problem opens the part that fixes it. Content taller than the screen scrolls.
- **Rare overlaps are left alone.** Two automatic pastes within half a second may not restore the original clipboard, a read-only field can swallow a paste that reported success, and a tray error during a recording isn't shown afterwards.
- **Paste checks the focused control, not the browser tab.** A change of tab inside the same browser window can't be detected from outside, so it still receives the text.
