import { describe, expect, it } from "vitest";
import { parseEvent, type DecoderEvent } from "../decoders/events";
import { bandOf, MAX_STATIONS, sortStations, STATION_DROP_MS, stations } from "./stations";

const NOW = 1_800_000_000_000;
let nextId = 0;

function decode(data: Record<string, unknown>, tsMs = NOW, kind = "ft8.message"): DecoderEvent {
  const e = parseEvent({
    id: ++nextId,
    ts_ms: tsMs,
    device: "dev0",
    kind,
    source: "org.superhet.decoder.ft8",
    value: "x",
    meta: { data: { mode: "ft8", ...data } },
  });
  if (!e) throw new Error("fixture");
  return e;
}

const HOME = { lat: 50, lon: 10 };

describe("stations", () => {
  it("aggregates per callsign and band and remembers the locator", () => {
    const list = stations(
      [
        decode(
          { callsign: "K1ABC", grid: "FN42", snr: -3, rf_hz: 14_075_000, cq: true },
          NOW - 30_000,
        ),
        decode({
          callsign: "K1ABC",
          snr: -10,
          rf_hz: 14_075_000,
          to: "DL1ABC",
          message: "DL1ABC K1ABC RR73",
        }),
        decode({ callsign: "K1ABC", snr: 1, rf_hz: 7_075_000 }),
        decode({ callsign: "...", snr: 1 }),
      ],
      "ft8",
      HOME,
      NOW,
    );
    expect(list.map((s) => s.key).sort()).toEqual(["K1ABC|20 m", "K1ABC|40 m"]);
    const s = list.find((x) => x.band === "20 m");
    expect(s).toMatchObject({
      count: 2,
      snr: -10,
      bestSnr: -3,
      grid: "FN42",
      cq: false,
      signoff: "RR73",
    });
    expect(s?.distanceKm).toBeGreaterThan(5000);
    expect(s?.bearing).toBeGreaterThan(270);
  });

  it("takes reports and markers from the adapter fields", () => {
    const [s] = stations(
      [decode({ callsign: "K1ABC", report: "R-05", low_confidence: true, ap: 2 })],
      "ft8",
      null,
      NOW,
    );
    expect(s).toMatchObject({
      report: "R-05",
      lowConfidence: true,
      apriori: true,
      distanceKm: null,
    });
  });

  it("separates the modes and reads WSPR spots", () => {
    const events = [
      decode({ mode: "ft4", callsign: "A1A" }),
      decode({ mode: "wspr", callsign: "B1B", power_dbm: 23, drift: -1 }, NOW, "wspr.spot"),
    ];
    expect(stations(events, "ft8", null, NOW)).toEqual([]);
    expect(stations(events, "wspr", null, NOW)).toMatchObject([
      { callsign: "B1B", powerDbm: 23, drift: -1 },
    ]);
  });

  it("drops old stations, caps the list and sorts it", () => {
    expect(
      stations([decode({ callsign: "K1ABC" }, NOW - STATION_DROP_MS - 1)], "ft8", null, NOW),
    ).toEqual([]);
    const many = Array.from({ length: MAX_STATIONS + 2 }, (_, i) =>
      decode({ callsign: `K${i}A`, snr: i }, NOW - i),
    );
    const list = stations(many, "ft8", null, NOW);
    expect(list).toHaveLength(MAX_STATIONS);
    expect(sortStations(list, "snr")[0]?.snr).toBe(MAX_STATIONS - 1);
    expect(sortStations(list, "newest")[0]?.snr).toBe(0);
  });

  it("names the bands", () => {
    expect(bandOf(144_175_000)).toBe("2 m");
    expect(bandOf(100_000_000)).toBeNull();
    expect(bandOf(null)).toBeNull();
  });
});
