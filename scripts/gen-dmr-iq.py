#!/usr/bin/env python3
"""Synthetic DMR signals (ETSI TS 102 361-1), for testing the DMR plugin with a real dsd-fme.

Two kinds of transmission:
  simplex   one radio on the channel (direct mode): a burst every 60 ms, noise in between
  repeater  a base station with both timeslots; idle bursts where nobody talks

Voice is one constant vocoder frame (a steady hum), so nothing here contains or needs a vocoder. IDs are made up. Output is what an NFM receiver delivers (48 kHz s16le mono), or IQ
(complex u8, as an RTL-SDR delivers it) with --iq RATE.

  scripts/gen-dmr-iq.py simplex  out.s16
  scripts/gen-dmr-iq.py repeater out.s16
  scripts/gen-dmr-iq.py repeater out.cu8 --iq 2048000 --offset 100000
"""

import argparse

import numpy as np

SPS = 10  # samples per symbol at 48 kHz (4800 symbols/s)
DEVIATION = 648.0  # Hz per symbol unit (+-1, +-3)

SYNC = {
    ("ms", "voice"): 0x7F7D5DD57DFD,
    ("ms", "data"): 0xD5D7F77FD757,
    ("bs", "voice"): 0x755FD7DF75F7,
    ("bs", "data"): 0xDFF57D75DF5D,
}
LC_HEADER, TERMINATOR, IDLE = 1, 2, 9
RS_MASK = {LC_HEADER: 0x96, TERMINATOR: 0x99}
VOICE_FRAME = bytes.fromhex("581b6234b158595791")
IDLE_BITS = bytes.fromhex("ff83df1732094ed1e7cd8a91")

# Parity parts of the systematic generator matrices, one row per information bit.
GOLAY_20_8 = [0x3DA, 0xD99, 0x6CD, 0x367, 0xDC6, 0xA97, 0x93E, 0x8EB]
QR_16_7 = [0x04F, 0x11E, 0x1B7, 0x1E2, 0x1C9, 0x0E5, 0x073]


def bits(value, count):
    return [(value >> (count - 1 - i)) & 1 for i in range(count)]


def from_bytes(data):
    return [b for byte in data for b in bits(byte, 8)]


def systematic(info, rows, parity_bits):
    parity = 0
    for bit, row in zip(info, rows, strict=True):
        parity ^= row if bit else 0
    return info + bits(parity, parity_bits)


def xor(d, *taps):
    return sum(d[t] for t in taps) & 1


def hamming_15_11(d):
    return [xor(d, 0, 1, 2, 3, 5, 7, 8), xor(d, 1, 2, 3, 4, 6, 8, 9),
            xor(d, 2, 3, 4, 5, 7, 9, 10), xor(d, 0, 1, 2, 4, 6, 7, 10)]


def hamming_13_9(d):
    return [xor(d, 0, 1, 3, 5, 6), xor(d, 0, 1, 2, 4, 6, 7),
            xor(d, 0, 1, 2, 3, 5, 7, 8), xor(d, 0, 2, 4, 5, 8)]


def bptc_196_96(info):
    """96 information bits to the 196 bits of a data burst."""
    grid = np.zeros((13, 15), dtype=int)
    cells = [0, 0, 0] + info  # three reserved bits first
    for r in range(9):
        grid[r, :11] = cells[r * 11:r * 11 + 11]
        grid[r, 11:] = hamming_15_11(grid[r, :11])
    for c in range(15):
        grid[9:, c] = hamming_13_9(grid[:9, c])
    flat = [0, *grid.reshape(-1)]
    out = [0] * 196
    for i, bit in enumerate(flat):
        out[(i * 181) % 196] = int(bit)
    return out


def rs_12_9(data):
    """The three parity bytes of the full link control, most significant first."""
    def mul(a, b):
        r = 0
        while b:
            if b & 1:
                r ^= a
            a = (a << 1) ^ (0x11D if a & 0x80 else 0)
            b >>= 1
        return r

    parity = [0, 0, 0]
    for byte in data:
        fb = byte ^ parity[2]
        parity = [mul(64, fb), parity[0] ^ mul(56, fb), parity[1] ^ mul(14, fb)]
    return bytes(reversed(parity))


def link_control(call):
    return bytes([0 if call["group"] else 3, 0, call["service"]]) \
        + call["dst"].to_bytes(3, "big") + call["src"].to_bytes(3, "big")


def data_burst(side, cc, kind, payload):
    info = bptc_196_96(from_bytes(payload))
    slot_type = systematic(bits(cc, 4) + bits(kind, 4), GOLAY_20_8, 12)
    return info[:98] + slot_type[:10] + bits(SYNC[side, "data"], 48) + slot_type[10:] + info[98:]


def lc_burst(side, cc, kind, call):
    lc = link_control(call)
    parity = bytes(b ^ RS_MASK[kind] for b in rs_12_9(lc))
    return data_burst(side, cc, kind, lc + parity)


def embedded_lc(lc):
    """The link control as four fragments of 32 bits, for the voice bursts B to E."""
    info = from_bytes(lc)
    check = bits(sum(lc) % 31, 5)
    grid = np.zeros((8, 16), dtype=int)
    pos = 0
    for r in range(7):
        n = 11 if r < 2 else 10
        grid[r, :n] = info[pos:pos + n]
        pos += n
        if r >= 2:
            grid[r, 10] = check[r - 2]
        d = grid[r]
        grid[r, 11:15] = hamming_15_11(d)
        grid[r, 15] = xor(d, 0, 2, 5, 6, 8, 9, 10)
    grid[7] = grid[:7].sum(axis=0) & 1
    raw = [int(b) for b in grid.T.reshape(-1)]
    return [raw[i:i + 32] for i in range(0, 128, 32)]


def voice_burst(side, cc, index, fragments):
    voice = from_bytes(VOICE_FRAME * 3)
    if index == 0:
        middle = bits(SYNC[side, "voice"], 48)
    else:
        lcss = {1: 1, 2: 3, 3: 3, 4: 2, 5: 0}[index]
        emb = systematic(bits(cc, 4) + [0] + bits(lcss, 2), QR_16_7, 9)
        middle = emb[:8] + (fragments[index - 1] if index < 5 else [0] * 32) + emb[8:]
    return voice[:108] + middle + voice[108:]


def call_bursts(side, cc, call):
    """All bursts of a call: header, whole superframes of 360 ms, terminator."""
    fragments = embedded_lc(link_control(call))
    out = [lc_burst(side, cc, LC_HEADER, call)] * 2
    for _ in range(max(1, round(call["seconds"] / 0.36))):
        out += [voice_burst(side, cc, i, fragments) for i in range(6)]
    return out + [lc_burst(side, cc, TERMINATOR, call)]


def cach(slot):
    tact = [1, slot, 0, 0]  # busy, next burst's slot, single fragment
    tact += [xor(tact, 0, 1, 2), xor(tact, 1, 2, 3), xor(tact, 0, 1, 3)]
    out = [0] * 24
    for place, bit in zip((0, 4, 8, 12, 14, 18, 22), tact, strict=True):
        out[place] = bit
    return out


def symbols(stream):
    level = {(0, 1): 3, (0, 0): 1, (1, 0): -1, (1, 1): -3}
    return [level[a, b] for a, b in zip(stream[::2], stream[1::2], strict=True)]


def schedule(calls, slot, side, cc, total):
    """The burst of each 60 ms frame of a slot; None = silent."""
    frames = [None] * total
    for call in calls:
        if call["slot"] == slot:
            first = round(call["at"] / 0.06)
            for i, burst in enumerate(call_bursts(side, cc, call)):
                if first + i < total:
                    frames[first + i] = burst
    return frames


def transmission(kind, calls, cc, seconds):
    """Symbols of the whole recording and a mask of when the carrier is on."""
    total = round(seconds / 0.06)
    sym, on = [], []
    if kind == "simplex":
        for burst in schedule(calls, 0, "ms", cc, total):
            sym += (symbols(burst) if burst else [0] * 132) + [0] * 156
            on += [burst is not None] * 132 + [False] * 156
    else:
        idle = data_burst("bs", cc, IDLE, IDLE_BITS)
        slots = [schedule(calls, s, "bs", cc, total) for s in (0, 1)]
        for i in range(total):
            for s in (0, 1):
                sym += symbols(cach(s) + (slots[s][i] or idle))
        on = [True] * len(sym)
    return np.array(sym, dtype=float), np.array(on)


def rrc(alpha=0.2, span=8):
    t = np.arange(-span * SPS, span * SPS + 1) / SPS
    with np.errstate(divide="ignore", invalid="ignore"):
        h = (np.sin(np.pi * t * (1 - alpha)) + 4 * alpha * t * np.cos(np.pi * t * (1 + alpha))) \
            / (np.pi * t * (1 - (4 * alpha * t) ** 2))
    h[span * SPS] = 1 + alpha * (4 / np.pi - 1)
    edge = np.isclose(np.abs(4 * alpha * t), 1)
    h[edge] = alpha / np.sqrt(2) * ((1 + 2 / np.pi) * np.sin(np.pi / (4 * alpha))
                                    + (1 - 2 / np.pi) * np.cos(np.pi / (4 * alpha)))
    return h


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    ap.add_argument("kind", choices=("simplex", "repeater"))
    ap.add_argument("out")
    ap.add_argument("--colour-code", type=int, default=1)
    ap.add_argument("--iq", type=int, metavar="RATE", help="write complex u8 IQ at this rate (multiple of 48000)")
    ap.add_argument("--offset", type=float, default=0.0, help="carrier offset in Hz (with --iq)")
    ap.add_argument("--snr", type=float, default=25.0, help="in 12.5 kHz, dB")
    args = ap.parse_args()

    def call(slot, at, seconds, dst, src, group=True, service=0):
        return {"slot": slot, "at": at, "seconds": seconds, "dst": dst, "src": src, "group": group,
                "service": service}

    if args.kind == "simplex":
        calls, seconds = [call(0, 0.6, 2.2, 9, 1234567), call(0, 4.2, 1.5, 7654321, 1234567, group=False)], 7.2
    else:
        calls = [call(0, 0.6, 3.2, 9001, 1200001), call(1, 1.8, 3.6, 9002, 1200002),
                 call(0, 5.4, 1.5, 9001, 1200003, service=0x40)]
        seconds = 8.4
    sym, on = transmission(args.kind, calls, args.colour_code, seconds)

    rng = np.random.default_rng(1)
    impulses = np.zeros(len(sym) * SPS)
    impulses[::SPS] = sym
    freq = np.convolve(impulses, rrc(), "same") * DEVIATION
    gate = np.repeat(on, SPS).astype(float)

    rate = args.iq or 48000
    if rate % 48000 and args.iq:
        n = int(len(freq) * rate / 48000)
        at = np.arange(n) * 48000 / rate
        freq = np.interp(at, np.arange(len(freq)), freq)
        gate = np.interp(at, np.arange(len(gate)), gate)
    elif args.iq:
        freq, gate = np.repeat(freq, rate // 48000), np.repeat(gate, rate // 48000)
    phase = 2 * np.pi * np.cumsum(freq + args.offset) / rate
    amplitude = 0.3
    noise = amplitude * 10 ** (-args.snr / 20) * np.sqrt(rate / 12500 / 2)
    iq = amplitude * gate * np.exp(1j * phase) \
        + noise * (rng.standard_normal(len(freq)) + 1j * rng.standard_normal(len(freq)))
    if args.iq:
        pairs = np.empty(2 * len(iq))
        pairs[::2], pairs[1::2] = iq.real, iq.imag
        np.clip(np.round(pairs * 127.5 + 127.5), 0, 255).astype(np.uint8).tofile(args.out)
        return
    # An NFM receiver: 12.5 kHz channel filter, then the discriminator (+-5 kHz = full scale).
    taps = np.sinc(np.arange(-64, 65) * 2 * 6250 / 48000) * np.hamming(129)
    iq = np.convolve(iq, taps / taps.sum(), "same")
    audio = np.angle(iq[1:] * np.conj(iq[:-1])) * 48000 / (2 * np.pi) / 5000
    np.clip(np.round(audio * 32767), -32768, 32767).astype("<i2").tofile(args.out)


if __name__ == "__main__":
    main()
