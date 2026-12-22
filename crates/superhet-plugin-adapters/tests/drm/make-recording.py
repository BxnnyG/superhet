#!/usr/bin/env python3
"""Turn Dream's transmitter output into the golden recording `mode-b-10khz.cs8`.

Dream's transmitter writes interleaved s16le IQ at 48 kHz with the signal on a 6 kHz IF. The
plugin hands Dream a 0 Hz IF signal (`-c 6`, like the VFO baseband), so the signal is shifted down
by the IF, cropped and quantised to 8 bit (interleaved signed 8-bit I/Q, "cs8"; Dream decodes it
with a WMER of about 44 dB). See README.md for the whole procedure.

usage: make-recording.py tx.iq6000.s16 mode-b-10khz.cs8 [seconds] [if_hz]
"""

import array
import cmath
import math
import sys

RATE = 48_000


def main() -> None:
    src, dst = sys.argv[1], sys.argv[2]
    seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 7.0
    if_hz = float(sys.argv[4]) if len(sys.argv) > 4 else 6000.0
    raw = array.array("h")
    with open(src, "rb") as f:
        raw.frombytes(f.read())
    frames = min(len(raw) // 2, int(seconds * RATE))
    w = -2 * math.pi * if_hz / RATE
    shifted = []
    for n in range(frames):
        z = complex(raw[2 * n], raw[2 * n + 1]) * cmath.exp(1j * w * n)
        shifted.append(z.real)
        shifted.append(z.imag)
    scale = 127.0 / max(abs(v) for v in shifted)
    out = bytes(round(v * scale) & 0xFF for v in shifted)
    with open(dst, "wb") as f:
        f.write(out)
    print(f"{len(out)} bytes, {frames / RATE:.1f} s")


if __name__ == "__main__":
    main()
