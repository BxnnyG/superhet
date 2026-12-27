#!/usr/bin/env python3
"""Synthetic DMR signals (ETSI TS 102 361-1), for testing the DMR plugin with a real dsd-fme.

Two kinds of transmission:
  simplex   one radio on the channel (direct mode): a burst every 60 ms, noise in between
  repeater  a base station with both timeslots; idle bursts where nobody talks

Two more kinds carry what a network sends besides voice:
  talker    a repeater: talker alias and position in the embedded link control of a call, and on the
            other slot a call announced by a privacy header
  data      a repeater: system broadcast and channel grants (CSBK), a text message and a position
            report (IP data)

Voice is a constant vocoder frame (a steady hum; a second one for the other slot), so nothing here
contains or needs a vocoder. IDs, names and places are made up. Output is what an NFM receiver delivers (48 kHz s16le mono), or IQ
(complex u8, as an RTL-SDR delivers it) with --iq RATE.

  scripts/gen-dmr-iq.py simplex  out.s16
  scripts/gen-dmr-iq.py repeater out.s16
  scripts/gen-dmr-iq.py talker   out.s16
  scripts/gen-dmr-iq.py data     out.s16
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
PI_HEADER, LC_HEADER, TERMINATOR, CSBK, DATA_HEADER, DATA_HALF, IDLE = 0, 1, 2, 3, 6, 7, 9
# Masks of the CRC-CCITT of 12 byte data bursts.
CRC_MASK = {PI_HEADER: 0x6969, CSBK: 0xA5A5, DATA_HEADER: 0xCCCC}
RS_MASK = {LC_HEADER: 0x96, TERMINATOR: 0x99}
VOICE_FRAME = bytes.fromhex("581b6234b158595791")
OTHER_VOICE_FRAME = bytes.fromhex("2051159a0f89f2c6da")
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


def with_crc(kind, body):
    """Ten bytes and their masked CRC-CCITT: a CSBK, a data header or a privacy header."""
    crc = 0
    for byte in body:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021 if crc & 0x8000 else crc << 1) & 0xFFFF
    return bytes(body) + ((crc ^ 0xFFFF ^ CRC_MASK[kind]).to_bytes(2, "big"))


def crc32_of_blocks(data):
    """The CRC over the blocks of a data transfer, which covers the bytes swapped in pairs."""
    swapped = bytes(data[i ^ 1] for i in range(len(data)))
    crc = 0
    for byte in swapped:
        crc ^= byte << 24
        for _ in range(8):
            crc = ((crc << 1) ^ 0x04C11DB7 if crc & 0x80000000 else crc << 1) & 0xFFFFFFFF
    return crc.to_bytes(4, "little")


def alias_lcs(name):
    """Talker alias header and blocks (ISO 8859, ETSI TS 102 361-2 7.1.1.4)."""
    text = name.encode("latin-1")
    out = [bytes([4, 0, 0x40 | len(text) << 1]) + text[:6].ljust(6, b"\0")]
    for block in range(3):
        part = text[6 + 7 * block:13 + 7 * block]
        if part:
            out.append(bytes([5 + block, 0]) + part.ljust(7, b"\0"))
    return out


def gps_lc(lat, lon, error=1):
    """GPS info link control: position error class, 25 bits longitude, 24 bits latitude."""
    value = error << 49 | (round(lon * 2 ** 25 / 360) & 0x1FFFFFF) << 24 \
        | (round(lat * 2 ** 24 / 180) & 0xFFFFFF)
    return bytes([8, 0]) + value.to_bytes(7, "big")


def csbk(opcode, data, fid=0):
    return with_crc(CSBK, bytes([0x80 | opcode, fid]) + bytes(data))


def ip_transfer(src, dst, port, payload):
    """Data header and rate 1/2 blocks of an unconfirmed IP/UDP transfer between two radios."""
    udp = port.to_bytes(2, "big") * 2 + (8 + len(payload)).to_bytes(2, "big") + bytes(2) + payload
    ip = bytearray([0x45, 0, *(20 + len(udp)).to_bytes(2, "big"), 0, 1, 0, 0, 64, 17, 0, 0,
                    12, *src.to_bytes(3, "big"), 12, *dst.to_bytes(3, "big")])
    total = sum(int.from_bytes(ip[i:i + 2], "big") for i in range(0, 20, 2))
    ip[10:12] = (~((total & 0xFFFF) + (total >> 16)) & 0xFFFF).to_bytes(2, "big")
    packet = bytes(ip) + udp
    blocks = (len(packet) + 4 + 11) // 12
    pad = blocks * 12 - 4 - len(packet)
    header = with_crc(DATA_HEADER, bytes([(pad & 0x10) | 2, 4 << 4 | (pad & 15),
                                          *dst.to_bytes(3, "big"), *src.to_bytes(3, "big"),
                                          0x80 | blocks, 0]))
    body = packet + bytes(pad)
    body += crc32_of_blocks(body)
    return [(DATA_HEADER, header)] * 2 + [(DATA_HALF, body[i:i + 12]) for i in range(0, len(body), 12)]


def text_message(src, dst, text):
    """A text message of the common IP messaging service (UDP port 4007)."""
    body = bytes([0xE0, 0]) + text.encode("utf-16-be")
    return ip_transfer(src, dst, 4007, len(body).to_bytes(2, "big") + body)


def position_report(src, dst, lat, lon):
    """A triggered location report (LRRP, UDP port 4001) with a point-2d."""
    point = b"\x66" + (round(lat * 2 ** 32 / 180) & 0xFFFFFFFF).to_bytes(4, "big") \
        + (round(lon * 2 ** 32 / 360) & 0xFFFFFFFF).to_bytes(4, "big")
    body = bytes([0x22, 1]) + point
    return ip_transfer(src, dst, 4001, bytes([0x0D, len(body)]) + body)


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


def voice_burst(side, cc, index, fragments, frame=VOICE_FRAME):
    voice = from_bytes(frame * 3)
    if index == 0:
        middle = bits(SYNC[side, "voice"], 48)
    else:
        lcss = {1: 1, 2: 3, 3: 3, 4: 2, 5: 0}[index]
        emb = systematic(bits(cc, 4) + [0] + bits(lcss, 2), QR_16_7, 9)
        middle = emb[:8] + (fragments[index - 1] if index < 5 else [0] * 32) + emb[8:]
    return voice[:108] + middle + voice[108:]


def call_bursts(side, cc, call):
    """All bursts of a call: header, whole superframes of 360 ms, terminator. The embedded link
    control takes the call's entries in turn, one per superframe."""
    embedded = [embedded_lc(lc) for lc in call.get("embedded") or [link_control(call)]]
    out = [lc_burst(side, cc, LC_HEADER, call)] * 2
    if call.get("privacy"):
        algorithm, key_id = call["privacy"]
        out.append(data_burst(side, cc, PI_HEADER, with_crc(PI_HEADER, bytes(
            [algorithm, 0x10, key_id, 0x12, 0x34, 0x56, 0x78, *call["dst"].to_bytes(3, "big")]))))
    for n in range(max(1, round(call["seconds"] / 0.36))):
        fragments = embedded[n % len(embedded)]
        out += [voice_burst(side, cc, i, fragments, call.get("frame", VOICE_FRAME)) for i in range(6)]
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
            bursts = [data_burst(side, cc, *b) for b in call["data"]] if "data" in call \
                else call_bursts(side, cc, call)
            for i, burst in enumerate(bursts):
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
    ap.add_argument("kind", choices=("simplex", "repeater", "talker", "data"))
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
    elif args.kind == "repeater":
        calls = [call(0, 0.6, 3.2, 9001, 1200001), call(1, 1.8, 3.6, 9002, 1200002),
                 call(0, 5.4, 1.5, 9001, 1200003, service=0x40)]
        calls[1]["frame"] = OTHER_VOICE_FRAME
        seconds = 8.4
    elif args.kind == "talker":
        talker = call(0, 0.6, 4.3, 9001, 1200001, service=0x80 | 0x08 | 0x02)
        talker["embedded"] = [link_control(talker), *alias_lcs("N0CALL Test Radio"),
                              gps_lc(48.137, 11.575)]
        private = call(1, 1.2, 2.2, 9002, 1200002, service=0x40)
        private["privacy"] = (0x21, 7)
        private["frame"] = OTHER_VOICE_FRAME
        calls, seconds = [talker, private], 5.8
    else:
        def burst(slot, at, *bursts):
            return {"slot": slot, "at": at, "data": list(bursts)}

        def block(kind, payload):
            return [(kind, payload)] * 2

        calls = [
            # Tier III system broadcast, then a talkgroup voice channel grant and a preamble.
            burst(0, 0.6, *block(CSBK, csbk(0x19, [0, 0, 0x02, 0x00, 0x40, 0x0B, 0, 0]))),
            burst(1, 0.9, *block(CSBK, csbk(0x30, [0x01, 0x20, 0x00, 0x23, 0x29, 0x12, 0x4F, 0x81]))),
            burst(0, 1.2, *block(CSBK, csbk(0x3D, [0x00, 0x04, 0x12, 0x4F, 0x82, 0x12, 0x4F, 0x81]))),
            burst(0, 1.6, *text_message(1200001, 1200002, "Hello from the synthetic repeater")),
            burst(1, 2.6, *position_report(1200002, 16777000, 52.5163, 13.3777)),
            # Connect Plus: neighbour sites and a group voice channel grant.
            burst(0, 3.6, *block(CSBK, csbk(0x01, [2, 5, 7, 0, 0, 0, 0, 0], fid=0x06))),
            burst(1, 3.9, *block(CSBK, csbk(0x03, [0x12, 0x4F, 0x81, 0x00, 0x23, 0x29, 0x38, 0x02],
                                            fid=0x06))),
            # A broadcast grant, and a message that pretends to be a line of the decoder's log.
            burst(0, 4.2, *block(CSBK, csbk(0x32, [0x01, 0x20, 0x00, 0x23, 0x2A, 0x12, 0x4F, 0x81]))),
            burst(1, 4.6, *text_message(1200001, 1200002,
                                        "Sync: +DMR [slot1] slot2 | Color Code=09 | TLC")),
        ]
        seconds = 6.2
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
