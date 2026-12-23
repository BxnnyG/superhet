#!/usr/bin/env python3
"""Stand-in for AIS-catcher that sends a small fleet as NMEA `!AIVDM` sentences.

Used by the browser smoke test of the vessel panel (scripts/e2e-stack.sh) and by
tests/datalink_plugins.rs (`--once`). One cycle = every station once; the ship "EVER GIVEN" moves
west on every cycle and changes its ETA minute, which the adapter counts as news, so every cycle
writes a history event with a new position. Without `--once` it keeps sending a cycle every 1.5
seconds until its stdin is closed (the adapter feeds it IQ it ignores).

The fleet covers every kind of station the panel handles: a class A cargo ship with exact
dimensions, a moored tanker, a class B sailing yacht, an aid to navigation, a base station and a
SAR aircraft. The positions are in the German Bight; the MMSIs carry real MIDs (211 Germany,
244 Netherlands).
"""

import math
import select
import sys


def armor(bits):
    """Bits (a list of 0/1) to the 6-bit ASCII payload and the number of fill bits."""
    fill = (-len(bits)) % 6
    bits = bits + [0] * fill
    out = []
    for i in range(0, len(bits), 6):
        v = 0
        for b in bits[i : i + 6]:
            v = (v << 1) | b
        v += 48
        if v > 87:
            v += 8
        out.append(chr(v))
    return "".join(out), fill


class Bits:
    def __init__(self):
        self.bits = []

    def u(self, value, n):
        value = int(value)
        self.bits += [(value >> s) & 1 for s in range(n - 1, -1, -1)]
        return self

    def s(self, value, n):
        value = int(value)
        return self.u(value & ((1 << n) - 1), n)

    def text(self, value, n):
        for i in range(n):
            c = value[i] if i < len(value) else "@"
            v = ord(c)
            self.u(v - 64 if v >= 64 else v, 6)
        return self

    def pad(self, n):
        self.bits += [0] * (n - len(self.bits))
        return self


def checksum(body):
    c = 0
    for ch in body:
        c ^= ord(ch)
    return f"{c:02X}"


def sentences(bits, seq="1"):
    payload, fill = armor(bits.bits)
    parts = [payload[i : i + 60] for i in range(0, len(payload), 60)]
    out = []
    for n, part in enumerate(parts, 1):
        f = fill if n == len(parts) else 0
        sid = seq if len(parts) > 1 else ""
        body = f"AIVDM,{len(parts)},{n},{sid},A,{part},{f}"
        out.append(f"!{body}*{checksum(body)}")
    return out


def position(bits, lon, lat):
    bits.s(round(lon * 600000), 28).s(round(lat * 600000), 27)


def type1(mmsi, lat, lon, sog, cog, heading, status=0, rot=0.0):
    raw = round(4.733 * math.sqrt(abs(rot))) * (1 if rot >= 0 else -1)
    b = Bits().u(1, 6).u(0, 2).u(mmsi, 30).u(status, 4).s(raw, 8).u(round(sog * 10), 10).u(1, 1)
    position(b, lon, lat)
    b.u(round(cog * 10), 12).u(heading, 9).u(30, 6).u(0, 2).u(0, 3).u(0, 1).u(0, 19)
    return sentences(b)


def type5(mmsi, imo, callsign, name, ship_type, dims, eta, draught, destination):
    a, bb, c, d = dims
    month, day, hour, minute = eta
    b = Bits().u(5, 6).u(0, 2).u(mmsi, 30).u(0, 2).u(imo, 30)
    b.text(callsign, 7).text(name, 20).u(ship_type, 8)
    b.u(a, 9).u(bb, 9).u(c, 6).u(d, 6).u(1, 4)
    b.u(month, 4).u(day, 5).u(hour, 5).u(minute, 6).u(round(draught * 10), 8)
    b.text(destination, 20).u(0, 1).u(0, 1)
    return sentences(b)


def type18(mmsi, lat, lon, sog, cog, heading):
    b = Bits().u(18, 6).u(0, 2).u(mmsi, 30).u(0, 8).u(round(sog * 10), 10).u(1, 1)
    position(b, lon, lat)
    b.u(round(cog * 10), 12).u(heading, 9).u(30, 6).pad(168)
    return sentences(b)


def type24(mmsi, name, ship_type, callsign, dims):
    a = Bits().u(24, 6).u(0, 2).u(mmsi, 30).u(0, 2).text(name, 20).pad(168)
    da, db, dc, dd = dims
    b = Bits().u(24, 6).u(0, 2).u(mmsi, 30).u(1, 2).u(ship_type, 8).text("", 7)
    b.text(callsign, 7).u(da, 9).u(db, 9).u(dc, 6).u(dd, 6).pad(168)
    return sentences(a) + sentences(b)


def type21(mmsi, aton_type, name, lat, lon, dims):
    b = Bits().u(21, 6).u(0, 2).u(mmsi, 30).u(aton_type, 5).text(name, 20).u(1, 1)
    position(b, lon, lat)
    a, bb, c, d = dims
    b.u(a, 9).u(bb, 9).u(c, 6).u(d, 6).u(1, 4).u(30, 6).pad(272)
    return sentences(b)


def type4(mmsi, lat, lon):
    b = Bits().u(4, 6).u(0, 2).u(mmsi, 30).u(2026, 14).u(11, 4).u(24, 5).u(12, 5).u(0, 6).u(0, 6)
    b.u(1, 1)
    position(b, lon, lat)
    b.pad(168)
    return sentences(b)


def type9(mmsi, lat, lon, altitude, sog, cog):
    b = Bits().u(9, 6).u(0, 2).u(mmsi, 30).u(altitude, 12).u(sog, 10).u(1, 1)
    position(b, lon, lat)
    b.u(round(cog * 10), 12).pad(168)
    return sentences(b)


SPEEDS = [9.0, 12.3, 15.5, 21.0, 6.0, 0.3]


def cycle(n):
    """The NMEA lines of cycle `n`."""
    lines = []
    speed = SPEEDS[n % len(SPEEDS)]
    # A cargo ship under way, west along 52.0 N; the ETA minute changes: news for the adapter.
    lines += type1(244670316, 52.0123, 4.3 - 0.002 * n, speed, 270.4, 268, status=0, rot=3.2)
    lines += type5(
        244670316, 9321483, "PH1234", "EVER GIVEN", 71, (300, 100, 20, 38),
        (11, 24, 18, n % 60), 14.5, "NLRTM",
    )
    # A moored tanker.
    lines += type1(211000002, 53.55, 9.95, 0.0, 0.0, 90, status=5)
    lines += type5(211000002, 9123456, "DABC", "BERTA", 80, (120, 40, 10, 12), (0, 0, 24, 60), 8.0, "HAMBURG")
    # A class B sailing yacht.
    lines += type18(211123456, 54.18, 7.9, 5.5, 140.0, 142)
    lines += type24(211123456, "SEGLER", 36, "DD1234", (8, 4, 2, 2))
    # A buoy, a base station, a SAR aircraft.
    lines += type21(992111001, 13, "FAIRWAY 3", 54.0, 8.1, (1, 1, 1, 1))
    lines += type4(2111000, 54.17, 7.89)
    lines += type9(111211001, 54.3, 7.7, 450, 90, 120.0)
    return lines


def main():
    if "--once" in sys.argv:
        for n in range(3):
            for line in cycle(n):
                print(line)
        return
    print("AIS-catcher (stand-in)", flush=True)
    n = 0
    stdin = sys.stdin.buffer
    while True:
        for line in cycle(n):
            print(line, flush=True)
        n += 1
        ready, _, _ = select.select([stdin], [], [], 1.5)
        if ready and not stdin.read1(65536):
            return


if __name__ == "__main__":
    main()
