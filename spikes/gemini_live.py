# /// script
# requires-python = ">=3.11"
# dependencies = ["websockets>=13"]
# ///
"""Spike: time Gemini Transcribe Live in push-to-talk mode.

Streams 16 kHz mono s16le PCM in real time, sends activityEnd at the end
(the simulated key release) and measures how long the final transcript takes.

Usage:
  uv run gemini_live.py --key-file KEYFILE clip.pcm [--mode SMART] [--vocab "pnpm,Tauri"]
"""

import argparse
import asyncio
import base64
import json
import time

import websockets

URL = (
    "wss://generativelanguage.googleapis.com/ws/"
    "google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
)
CHUNK_BYTES = 3200  # 100 ms of 16 kHz s16le mono


async def run(key, pcm, mode, vocab, verbose):
    transcription = {"languageCodes": ["en-US"], "mode": mode}
    if vocab:
        transcription["customVocabulary"] = vocab
    setup = {
        "setup": {
            "model": "models/gemini-3.5-transcribe-live",
            "generationConfig": {"responseModalities": ["TEXT"]},
            "inputAudioTranscription": transcription,
            "realtimeInputConfig": {
                "automaticActivityDetection": {"disabled": True}
            },
        }
    }

    t_open = time.perf_counter()
    async with websockets.connect(
        URL, additional_headers={"x-goog-api-key": key}, max_size=None
    ) as ws:
        await ws.send(json.dumps(setup))
        first = json.loads(await ws.recv())
        t_ready = time.perf_counter()
        if verbose or "setupComplete" not in first:
            print("setup reply:", json.dumps(first)[:500])

        final_parts, events = [], {}
        done = asyncio.Event()

        async def reader():
            async for raw in ws:
                msg = json.loads(raw)
                now = time.perf_counter()
                sc = msg.get("serverContent", {})
                if verbose:
                    print(f"{now - t_ready:6.2f}s", json.dumps(msg)[:300])
                if "interimInputTranscription" in sc:
                    events.setdefault("first_interim", now)
                if "inputTranscription" in sc:
                    text = sc["inputTranscription"].get("text", "")
                    if mode == "SMART":
                        final_parts[:] = [text]
                    else:
                        final_parts.append(text)
                    events["last_final"] = now
                if sc.get("turnComplete") or sc.get("generationComplete"):
                    events["complete"] = now
                    done.set()
                    return
                if "error" in msg or "goAway" in msg:
                    print("server:", json.dumps(msg)[:500])

        task = asyncio.create_task(reader())
        await ws.send(json.dumps({"realtimeInput": {"activityStart": {}}}))
        t_start = time.perf_counter()
        for i in range(0, len(pcm), CHUNK_BYTES):
            chunk = base64.b64encode(pcm[i : i + CHUNK_BYTES]).decode()
            await ws.send(json.dumps({"realtimeInput": {"audio": {
                "data": chunk, "mimeType": "audio/pcm;rate=16000"}}}))
            await asyncio.sleep(0.1)
        await ws.send(json.dumps({"realtimeInput": {"activityEnd": {}}}))
        t_release = time.perf_counter()

        try:
            await asyncio.wait_for(done.wait(), timeout=20)
        except asyncio.TimeoutError:
            print("no turnComplete within 20 s")
        task.cancel()

    def ms(key, base):
        return f"{(events[key] - base) * 1000:.0f} ms" if key in events else "n/a"

    print(f"[mode={mode} vocab={'yes' if vocab else 'no'}]")
    print(f"  connect+setup: {(t_ready - t_open) * 1000:.0f} ms")
    print(f"  first interim after speech start: {ms('first_interim', t_start)}")
    print(f"  last final text after release: {ms('last_final', t_release)}")
    print(f"  turn complete after release: {ms('complete', t_release)}")
    print("  text:", "".join(final_parts).strip() or "(none)")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key-file", required=True)
    p.add_argument("pcm")
    p.add_argument("--mode", default="VERBATIM", choices=["VERBATIM", "SMART"])
    p.add_argument("--vocab", default="")
    p.add_argument("-v", "--verbose", action="store_true")
    a = p.parse_args()
    with open(a.key_file, encoding="utf-8") as f:
        key = f.read().strip()
    with open(a.pcm, "rb") as f:
        pcm = f.read()
    vocab = [v.strip() for v in a.vocab.split(",") if v.strip()]
    asyncio.run(run(key, pcm, a.mode, vocab, a.verbose))


if __name__ == "__main__":
    main()
