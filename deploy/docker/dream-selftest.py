#!/usr/bin/env python3
"""Build-time self-test of the image's Dream (Dockerfile stage `dream`, plugins/drm).

Feeds the committed synthetic DRM recording (mode B, 10 kHz, 64-QAM, AAC; made with Dream's own
transmitter, crates/superhet-plugin-adapters/tests/drm/README.md) to the console receiver exactly as
the plugin adapter does (complex baseband, 48 kHz, 0 Hz IF on stdin) and checks what the plugin
relies on: it locks, reads the station label and bit rate, and writes audio. Dream keeps its own
clock for the status file (once a second), so the recording is fed at real time.

Usage: dream-selftest.py <dream> <recording.cs8>
"""

import json
import os
import subprocess
import sys
import tempfile
import threading
import time

RATE = 48000
CHUNK = RATE // 50  # 20 ms


def main() -> int:
    dream, recording = sys.argv[1], sys.argv[2]
    work = tempfile.mkdtemp(prefix="dream-selftest-")
    status = os.path.join(work, "status.json")
    cmd = [
        dream, "-n", "-c", "6", "-I", "-", "-O", "-mono",
        "--sigsrate", str(RATE), "--audsrate", str(RATE), "--status-file", status,
    ]
    child = subprocess.Popen(
        cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        cwd=work, env={**os.environ, "HOME": work},
    )
    audio = [0]
    log = []

    def drain_audio():
        while True:
            block = child.stdout.read(4096)
            if not block:
                return
            audio[0] += len(block)

    def drain_log():
        for line in child.stderr:
            log.append(line.decode("utf-8", "replace").strip())

    threading.Thread(target=drain_audio, daemon=True).start()
    threading.Thread(target=drain_log, daemon=True).start()

    data = open(recording, "rb").read()  # cs8: signed 8 bit I, Q
    seen = {"label": None, "bitrate": None, "codec": None, "msc_ok": False, "mode": None}

    def poll():
        try:
            doc = json.load(open(status))
        except (OSError, ValueError):
            return
        if doc.get("signal") and doc.get("services"):
            service = doc["services"][0]
            seen["label"] = service.get("label") or seen["label"]
            seen["codec"] = service.get("codec") or seen["codec"]
            seen["bitrate"] = service.get("bitrate") or seen["bitrate"]
            seen["mode"] = (doc.get("robustness"), doc.get("spectrum"), doc.get("msc_mode"))
            seen["msc_ok"] = seen["msc_ok"] or doc.get("msc") == "O"

    started = time.monotonic()
    for n, offset in enumerate(range(0, len(data), CHUNK * 2)):
        block = data[offset : offset + CHUNK * 2]
        # cs8 to s16le, I and Q alternating: the plugin host sends cs16.
        wide = bytearray()
        for b in block:
            wide += (((b - 256) if b > 127 else b) * 256).to_bytes(2, "little", signed=True)
        try:
            child.stdin.write(bytes(wide))
            child.stdin.flush()
        except BrokenPipeError:
            break
        poll()
        time.sleep(max(0.0, started + (n + 1) * 0.02 - time.monotonic()))
    # Dream never ends on its own: let the last status lines appear, then stop it.
    for _ in range(6):
        time.sleep(0.5)
        poll()
    child.kill()
    child.wait()

    problems = []
    if seen["label"] != "Superhet Test":
        problems.append(f"label {seen['label']!r}, expected 'Superhet Test'")
    if seen["codec"] != "AAC":
        problems.append(f"codec {seen['codec']!r}, expected 'AAC'")
    if not seen["bitrate"] or not 15 < seen["bitrate"] < 30:
        problems.append(f"bit rate {seen['bitrate']!r}")
    if seen["mode"] != ("B", 3, "64-QAM"):
        problems.append(f"mode {seen['mode']!r}, expected ('B', 3, '64-QAM')")
    if not seen["msc_ok"]:
        problems.append("the MSC never decoded")
    if audio[0] < 100_000:
        problems.append(f"only {audio[0]} bytes of audio")
    if not any("Got FAAD2 library" in line for line in log):
        problems.append("the FAAD2 DRM library was not found: " + " | ".join(log[:5]))
    if problems:
        print("dream self-test FAILED:", "; ".join(problems), file=sys.stderr)
        return 1
    print(f"dream self-test ok: {seen['label']}, {seen['codec']} {seen['bitrate']} kbit/s, {audio[0]} bytes of audio")
    return 0


if __name__ == "__main__":
    sys.exit(main())
