"""Export the Wispr Flow dictionary and dictation history (with audio) for reuse as a test set.

Usage: python -I export_wispr.py FLOW_SQLITE OUT_DIR
"""

import json
import pathlib
import sqlite3
import sys

db, out = sys.argv[1], pathlib.Path(sys.argv[2])
(out / "audio").mkdir(parents=True, exist_ok=True)
con = sqlite3.connect(
    "file:" + db.replace("\\", "/") + "?mode=ro&immutable=1", uri=True
)
con.row_factory = sqlite3.Row

dictionary = [
    dict(r)
    for r in con.execute(
        "select phrase, replacement, isSnippet, manualEntry, source, frequencyUsed"
        " from Dictionary where coalesce(isDeleted, 0) = 0 order by frequencyUsed desc"
    )
]
(out / "dictionary.json").write_text(json.dumps(dictionary, indent=2), encoding="utf-8")

count = with_audio = 0
with open(out / "history.jsonl", "w", encoding="utf-8") as f:
    for r in con.execute(
        "select transcriptEntityId, asrText, formattedText, editedText, timestamp,"
        " audio, status, app, url, e2eLatency, duration from History order by timestamp"
    ):
        row = dict(r)
        audio = row.pop("audio")
        row["audio_file"] = None
        if audio:
            name = f"{row['transcriptEntityId']}.wav"
            (out / "audio" / name).write_bytes(audio)
            row["audio_file"] = f"audio/{name}"
            with_audio += 1
        f.write(json.dumps(row, ensure_ascii=False) + "\n")
        count += 1

print(f"dictionary entries: {len(dictionary)}; history rows: {count}; audio files: {with_audio}")
