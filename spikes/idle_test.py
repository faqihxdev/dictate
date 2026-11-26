# /// script
# requires-python = ">=3.11"
# dependencies = ["websockets>=13"]
# ///
"""Spike: how long does an idle Gemini Live session stay usable after setupComplete?

Opens one session per wait time in parallel, idles, then sends a short audio turn.
Usage: uv run idle_test.py --key-file KEYFILE clips/tts-coding-prompt.pcm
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
SETUP = {
    "setup": {
        "model": "models/gemini-3.5-transcribe-live",
        "generationConfig": {"responseModalities": ["TEXT"]},
        "inputAudioTranscription": {"languageCodes": ["en-US"], "mode": "SMART"},
        "realtimeInputConfig": {"automaticActivityDetection": {"disabled": True}},
    }
}


async def probe(key, pcm, wait):
    start = time.perf_counter()
    try:
        async with websockets.connect(
            URL, additional_headers={"x-goog-api-key": key}, max_size=None
        ) as ws:
            await ws.send(json.dumps(SETUP))
            await ws.recv()
            closed_early = None
            try:
                msg = await asyncio.wait_for(ws.recv(), timeout=wait)
                closed_early = f"message during idle: {msg[:200]}"
            except asyncio.TimeoutError:
                pass
            except websockets.ConnectionClosed as e:
                return f"{wait:>4}s: CLOSED during idle after {time.perf_counter() - start:.0f}s ({e.code} {e.reason})"
            await ws.send(json.dumps({"realtimeInput": {"activityStart": {}}}))
            for i in range(0, min(len(pcm), 3200 * 20), 3200):
                data = base64.b64encode(pcm[i:i + 3200]).decode()
                await ws.send(json.dumps({"realtimeInput": {"audio": {
                    "data": data, "mimeType": "audio/pcm;rate=16000"}}}))
            await ws.send(json.dumps({"realtimeInput": {"activityEnd": {}}}))
            t0 = time.perf_counter()
            async for raw in ws:
                sc = json.loads(raw).get("serverContent", {})
                if "inputTranscription" in sc:
                    ms = (time.perf_counter() - t0) * 1000
                    return f"{wait:>4}s: OK, final {ms:.0f} ms ({closed_early or 'quiet idle'})"
            return f"{wait:>4}s: stream ended without transcript"
    except Exception as e:
        return f"{wait:>4}s: ERROR {type(e).__name__}: {e}"


async def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key-file", required=True)
    p.add_argument("pcm")
    a = p.parse_args()
    key = open(a.key_file, encoding="utf-8").read().strip()
    pcm = open(a.pcm, "rb").read()
    waits = [15, 60, 120, 240, 420, 600]
    for line in await asyncio.gather(*(probe(key, pcm, w) for w in waits)):
        print(line, flush=True)


asyncio.run(main())
