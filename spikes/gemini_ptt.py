# /// script
# requires-python = ">=3.11"
# dependencies = ["websockets>=13", "sounddevice>=0.5", "pynput>=1.7"]
# ///
"""Spike: hold-to-talk dictation against Gemini Transcribe Live, with timings.

Hold the hotkey (Right Ctrl by default) anywhere, speak, release. Each turn
prints the transcript and timings and is saved under recordings/ (WAV + JSONL)
so the clips can be reused as a test set.

Usage:
  uv run gemini_ptt.py --key-file KEYFILE [--mode SMART] [--turns 5]
"""

import argparse
import asyncio
import base64
import collections
import datetime
import json
import pathlib
import time
import wave

import sounddevice as sd
import websockets
from pynput import keyboard

URL = (
    "wss://generativelanguage.googleapis.com/ws/"
    "google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
)
RATE = 16000
BLOCK = 1600  # 100 ms
PREROLL_BLOCKS = 3
HERE = pathlib.Path(__file__).parent
OUT = HERE / "recordings"


def build_setup(mode, vocab):
    transcription = {"languageCodes": ["en-US"], "mode": mode}
    if vocab:
        transcription["customVocabulary"] = vocab
    return {
        "setup": {
            "model": "models/gemini-3.5-transcribe-live",
            "generationConfig": {"responseModalities": ["TEXT"]},
            "inputAudioTranscription": transcription,
            "realtimeInputConfig": {"automaticActivityDetection": {"disabled": True}},
        }
    }


async def open_session(key, setup):
    start = time.perf_counter()
    ws = await websockets.connect(
        URL, additional_headers={"x-goog-api-key": key}, max_size=None
    )
    await ws.send(json.dumps(setup))
    reply = json.loads(await ws.recv())
    if "setupComplete" not in reply:
        raise RuntimeError(f"setup failed: {reply}")
    return ws, time.perf_counter() - start


def audio_msg(chunk):
    data = base64.b64encode(chunk).decode()
    return json.dumps(
        {"realtimeInput": {"audio": {"data": data, "mimeType": "audio/pcm;rate=16000"}}}
    )


async def run(args, key, vocab):
    loop = asyncio.get_running_loop()
    events = asyncio.Queue()
    audio_q = asyncio.Queue()
    preroll = collections.deque(maxlen=PREROLL_BLOCKS)
    state = {"talking": False, "down": False}
    setup = build_setup(args.mode, vocab)
    hotkey = getattr(keyboard.Key, args.hotkey)
    OUT.mkdir(exist_ok=True)

    def on_audio(indata, frames, t, status):
        chunk = bytes(indata)
        if state["talking"]:
            loop.call_soon_threadsafe(audio_q.put_nowait, chunk)
        else:
            preroll.append(chunk)

    def on_press(k):
        if k == hotkey and not state["down"]:
            state["down"] = True
            loop.call_soon_threadsafe(events.put_nowait, "down")

    def on_release(k):
        if k == hotkey and state["down"]:
            state["down"] = False
            loop.call_soon_threadsafe(events.put_nowait, "up")

    listener = keyboard.Listener(on_press=on_press, on_release=on_release)
    listener.start()
    warm = asyncio.create_task(open_session(key, setup))
    print(f"Ready. Hold {args.hotkey}, speak, release. {args.turns} turns.", flush=True)

    with sd.RawInputStream(
        samplerate=RATE, channels=1, dtype="int16", blocksize=BLOCK, callback=on_audio
    ):
        for turn in range(1, args.turns + 1):
            while await events.get() != "down":
                pass
            t_down = time.perf_counter()
            pre = list(preroll)
            preroll.clear()
            while not audio_q.empty():
                audio_q.get_nowait()
            state["talking"] = True

            try:
                ws, setup_s = await warm
                await ws.send(json.dumps({"realtimeInput": {"activityStart": {}}}))
            except Exception:
                ws, setup_s = await open_session(key, setup)
                await ws.send(json.dumps({"realtimeInput": {"activityStart": {}}}))
            wait_ms = (time.perf_counter() - t_down) * 1000

            recorded = bytearray()
            for chunk in pre:
                recorded += chunk
                await ws.send(audio_msg(chunk))

            result = {"final": [], "first_interim": None, "final_at": None}
            done = asyncio.Event()

            async def reader():
                async for raw in ws:
                    msg = json.loads(raw)
                    sc = msg.get("serverContent", {})
                    now = time.perf_counter()
                    if "interimInputTranscription" in sc:
                        result["first_interim"] = result["first_interim"] or now
                        text = sc["interimInputTranscription"].get("text", "")
                        print("\r  … " + text[-110:].ljust(110), end="", flush=True)
                    if "inputTranscription" in sc:
                        text = sc["inputTranscription"].get("text", "")
                        if args.mode == "SMART":
                            result["final"][:] = [text]
                        else:
                            result["final"].append(text)
                        result["final_at"] = now
                    if sc.get("turnComplete") or sc.get("generationComplete"):
                        done.set()
                        return

            async def sender():
                while (chunk := await audio_q.get()) is not None:
                    recorded.extend(chunk)
                    await ws.send(audio_msg(chunk))

            read_task = asyncio.create_task(reader())
            send_task = asyncio.create_task(sender())
            while await events.get() != "up":
                pass
            state["talking"] = False
            await asyncio.sleep(0.15)  # let the last mic block arrive
            audio_q.put_nowait(None)
            await send_task
            await ws.send(json.dumps({"realtimeInput": {"activityEnd": {}}}))
            t_release = time.perf_counter()
            warm = asyncio.create_task(open_session(key, setup))

            try:
                await asyncio.wait_for(done.wait(), timeout=15)
            except asyncio.TimeoutError:
                print("\n  (no final transcript within 15 s)")
            read_task.cancel()
            await ws.close()

            text = "".join(result["final"]).strip()
            secs = len(recorded) / 2 / RATE
            final_ms = (
                round((result["final_at"] - t_release) * 1000) if result["final_at"] else None
            )
            interim_ms = (
                round((result["first_interim"] - t_down) * 1000)
                if result["first_interim"] else None
            )
            print(
                f"\r[{turn}] {secs:.1f}s audio | connection wait {wait_ms:.0f} ms"
                f" | final {final_ms} ms after release | first interim {interim_ms} ms"
                .ljust(120)
            )
            print(f"    {text}\n", flush=True)

            stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
            with wave.open(str(OUT / f"{stamp}.wav"), "wb") as w:
                w.setnchannels(1)
                w.setsampwidth(2)
                w.setframerate(RATE)
                w.writeframes(bytes(recorded))
            with open(OUT / "log.jsonl", "a", encoding="utf-8") as f:
                f.write(json.dumps({
                    "file": f"{stamp}.wav", "mode": args.mode, "vocab": bool(vocab),
                    "audio_s": round(secs, 2), "connection_wait_ms": round(wait_ms),
                    "final_after_release_ms": final_ms,
                    "first_interim_ms": interim_ms, "text": text,
                }) + "\n")

    listener.stop()
    try:
        ws, _ = await warm
        await ws.close()
    except Exception:
        pass


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key-file", required=True)
    p.add_argument("--mode", default="SMART", choices=["VERBATIM", "SMART"])
    p.add_argument("--vocab-file", default=str(HERE / "vocab.txt"))
    p.add_argument("--turns", type=int, default=5)
    p.add_argument("--hotkey", default="ctrl_r")
    args = p.parse_args()
    with open(args.key_file, encoding="utf-8") as f:
        key = f.read().strip()
    vocab_path = pathlib.Path(args.vocab_file)
    vocab = []
    if vocab_path.exists():
        vocab = [
            line.strip() for line in vocab_path.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.startswith("#")
        ]
    asyncio.run(run(args, key, vocab))


if __name__ == "__main__":
    main()
