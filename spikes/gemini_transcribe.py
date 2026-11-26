"""Spike: check access to Gemini Transcribe and time a few request variants.

Usage:
  python gemini_transcribe.py --key-file KEYFILE models
  python gemini_transcribe.py --key-file KEYFILE transcribe clip.wav [--mode smart] [--vocab "pnpm,Tauri"]
"""

import argparse
import base64
import json
import mimetypes
import sys
import time
import urllib.error
import urllib.request

BASE = "https://generativelanguage.googleapis.com/v1beta"
MODEL = "gemini-3.5-transcribe"


def call(method, url, key, body=None, extra_headers=None):
    headers = {"x-goog-api-key": key, "Content-Type": "application/json"}
    headers.update(extra_headers or {})
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            payload = json.loads(resp.read())
            status = resp.status
    except urllib.error.HTTPError as err:
        payload = err.read().decode(errors="replace")
        status = err.code
    return status, payload, time.perf_counter() - start


def list_models(key):
    status, payload, secs = call("GET", f"{BASE}/models?pageSize=1000", key)
    if status != 200:
        print(f"HTTP {status} ({secs:.2f}s): {payload}")
        return 1
    names = [m["name"] for m in payload.get("models", [])]
    hits = [n for n in names if "transcribe" in n]
    print(f"{len(names)} models visible; transcribe models: {hits or 'none'}")
    return 0 if hits else 2


def extract_text(payload):
    if isinstance(payload, dict):
        if "output_text" in payload:
            return payload["output_text"]
        try:
            return payload["steps"][0]["content"][0]["text"]
        except (KeyError, IndexError, TypeError):
            pass
        try:
            return payload["outputs"][-1]["text"]
        except (KeyError, IndexError, TypeError):
            pass
    return None


def transcribe(key, path, mode, vocab):
    mime = mimetypes.guess_type(path)[0] or "audio/wav"
    with open(path, "rb") as f:
        audio = base64.b64encode(f.read()).decode()
    config = {"mode": mode}
    if vocab:
        config["custom_vocabulary"] = vocab
    body = {
        "model": f"models/{MODEL}",
        "input": [{"type": "audio", "data": audio, "mime_type": mime}],
        "generation_config": {"transcription_config": config},
    }
    status, payload, secs = call(
        "POST", f"{BASE}/interactions", key, body, {"Api-Revision": "2026-05-20"}
    )
    label = f"mode={mode} vocab={'yes' if vocab else 'no'}"
    text = extract_text(payload) if status == 200 else None
    if text is None:
        shown = payload if isinstance(payload, str) else json.dumps(payload)[:2000]
        print(f"[{label}] HTTP {status} in {secs:.2f}s, unparsed response:\n{shown}")
        return 1
    print(f"[{label}] HTTP {status} in {secs:.2f}s\n{text}\n")
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--key-file", required=True)
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("models")
    t = sub.add_parser("transcribe")
    t.add_argument("audio")
    t.add_argument("--mode", default="verbatim", choices=["verbatim", "smart"])
    t.add_argument("--vocab", default="")
    args = parser.parse_args()

    with open(args.key_file, encoding="utf-8") as f:
        key = f.read().strip()

    if args.cmd == "models":
        return list_models(key)
    vocab = [v.strip() for v in args.vocab.split(",") if v.strip()]
    return transcribe(key, args.audio, args.mode, vocab)


if __name__ == "__main__":
    sys.exit(main())
