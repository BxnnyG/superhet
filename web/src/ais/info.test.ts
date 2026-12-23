import { describe, expect, it } from "vitest";
import {
  cargoClassText,
  formatEta,
  hullLatLngs,
  hullOutline,
  messageTypeText,
  rateOfTurnText,
  speedColor,
  trackKm,
} from "./info";
import { flagOfMid, flagOfMmsi, mmsiKind } from "./mid";
import { SPEED_UNITS, loadUnit, saveUnit, speedLegend, speedText } from "./units";
import { parseHistory } from "./history";

describe("flags and MMSI structure", () => {
  it("reads the flag from the country digits of a ship's MMSI", () => {
    expect(flagOfMmsi(211_000_001)?.country).toBe("Germany");
    expect(flagOfMmsi(244_670_316)?.code).toBe("NL");
    expect(flagOfMmsi(477_553_000)?.country).toBe("Hong Kong");
    expect(flagOfMmsi(235_000_001)?.country).toBe("United Kingdom");
    expect(flagOfMmsi(366_000_000)?.code).toBe("US");
    expect(flagOfMmsi(211_000_001)?.emoji).toBe("\u{1F1E9}\u{1F1EA}");
  });

  it("knows the MID of the special number ranges", () => {
    // Coast station 002 111 000 is German, an AtoN 992 111 000 too, SAR aircraft 111 211 000.
    expect(mmsiKind(2_111_000)).toEqual({ text: "Coast station", mid: 211 });
    expect(mmsiKind(992_111_000)).toEqual({ text: "Aid to navigation", mid: 211 });
    expect(mmsiKind(111_211_000)).toEqual({ text: "SAR aircraft", mid: 211 });
    expect(mmsiKind(982_111_000)).toEqual({
      text: "Craft tied to a parent ship",
      mid: 211,
    });
    expect(mmsiKind(970_123_456)).toEqual({
      text: "AIS-SART (survival craft transmitter)",
      mid: null,
    });
    expect(mmsiKind(972_000_001).text).toBe("Man-overboard device");
    expect(mmsiKind(974_000_001).text).toBe("EPIRB-AIS beacon");
    expect(mmsiKind(211_000_001)).toEqual({ text: "Ship station", mid: 211 });
  });

  it("has no flag for an unassigned MID", () => {
    expect(flagOfMid(999)).toBeNull();
    expect(flagOfMmsi(999_000_001)).toBeNull();
  });
});

describe("texts", () => {
  it("names the dangerous cargo class of a ship type", () => {
    expect(cargoClassText(71)).toBe("Dangerous goods, category X (major hazard)");
    expect(cargoClassText(82)).toBe("Dangerous goods, category Y");
    expect(cargoClassText(63)).toBe("Dangerous goods, category Z");
    expect(cargoClassText(74)).toBe("Dangerous goods, category OS (other substances)");
    expect(cargoClassText(76)).toBe("Reserved for future use");
    // Nothing to say for plain ships, fishing and special craft.
    expect(cargoClassText(70)).toBeNull();
    expect(cargoClassText(79)).toBeNull();
    expect(cargoClassText(30)).toBeNull();
    expect(cargoClassText(51)).toBeNull();
    expect(cargoClassText(null)).toBeNull();
  });

  it("describes the rate of turn", () => {
    expect(rateOfTurnText(null)).toBeNull();
    expect(rateOfTurnText(0)).toBe("Steady");
    expect(rateOfTurnText(12.4)).toBe("Turning to starboard at 12°/min");
    expect(rateOfTurnText(-3.2)).toBe("Turning to port at 3°/min");
    expect(rateOfTurnText(-720)).toBe("Turning to port at more than 10°/min");
  });

  it("writes the ETA with day, month and UTC", () => {
    expect(formatEta("11-24 18:30")).toBe("24 Nov 18:30 UTC");
    expect(formatEta("03-05")).toBe("5 Mar");
    expect(formatEta(null)).toBeNull();
    expect(formatEta("tomorrow")).toBe("tomorrow");
    expect(formatEta("13-01 00:00")).toBe("13-01 00:00");
  });

  it("names message types and falls back for unknown ones", () => {
    expect(messageTypeText(1)).toBe("Position report (class A, scheduled)");
    expect(messageTypeText(21)).toBe("Aid-to-navigation report");
    expect(messageTypeText(8)).toBe("Type 8");
  });
});

describe("hull geometry", () => {
  const ever = { bow: 300, stern: 100, port: 20, starboard: 38 };

  it("is a pentagon of the right length and beam, the antenna at the origin", () => {
    const pts = hullOutline(ever);
    expect(pts).toHaveLength(5);
    const ys = pts.map(([, y]) => y);
    const xs = pts.map(([x]) => x);
    expect(Math.min(...ys)).toBe(-300);
    expect(Math.max(...ys)).toBe(100);
    expect(Math.min(...xs)).toBe(-20);
    expect(Math.max(...xs)).toBe(38);
    // The bow tip is on the centre line, 9 m to starboard of the antenna.
    expect(pts[2]).toEqual([9, -300]);
  });

  it("is turned onto the map by the heading", () => {
    const hull = { bow: 100, stern: 0, port: 10, starboard: 10 };
    const east = hullLatLngs(hull, 50, 8, 90);
    // Heading east: the bow tip is 100 m east of the antenna, on the same latitude.
    expect(east[2]?.[0]).toBeCloseTo(50, 6);
    expect((east[2]?.[1] ?? 0) - 8).toBeCloseTo(
      100 / (111_320 * Math.cos((50 * Math.PI) / 180)),
      6,
    );
    // The port side of a ship heading east is to the north.
    expect((east[0]?.[0] ?? 0) - 50).toBeGreaterThan(0);
    const north = hullLatLngs(hull, 50, 8, 0);
    expect((north[2]?.[0] ?? 0) - 50).toBeCloseTo(100 / 111_320, 6);
  });
});

describe("track colour and legend", () => {
  it("colours by speed band", () => {
    expect(speedColor(null)).toBe(speedColor(0));
    expect(speedColor(0.2)).toBe("#9ca3af");
    expect(speedColor(3)).toBe("#38bdf8");
    expect(speedColor(5)).toBe("#34d399");
    expect(speedColor(12)).toBe("#facc15");
    expect(speedColor(17)).toBe("#fb923c");
    expect(speedColor(30)).toBe("#f87171");
  });

  it("adds up the track length", () => {
    const at = (lat: number, lon: number) => ({ lat, lon, tsMs: 0, sogKn: 5 });
    expect(trackKm([at(50, 8)])).toBe(0);
    // One degree of latitude is about 111 km.
    expect(trackKm([at(50, 8), at(51, 8)])).toBeCloseTo(111.2, 0);
  });

  it("writes the legend in the chosen unit", () => {
    const kn = speedLegend("kn").map((b) => b.label);
    expect(kn[0]).toBe("under 0.5 kn");
    expect(kn[2]).toBe("5 to 10 kn");
    expect(kn[5]).toBe("over 20 kn");
    const kmh = speedLegend("kmh").map((b) => b.label);
    expect(kmh[2]).toBe("9 to 19 km/h");
    expect(kmh[5]).toBe("over 37 km/h");
  });
});

describe("speed unit", () => {
  it("shows the chosen unit and puts the other one in the tooltip", () => {
    expect(speedText(12.3, "kn")).toEqual({ text: "12.3 kn", other: "22.8 km/h" });
    expect(speedText(12.3, "kmh")).toEqual({ text: "22.8 km/h", other: "12.3 kn" });
    expect(speedText(null, "kn")).toBeNull();
  });

  it("is kept in the browser and falls back to knots", () => {
    const store = new Map<string, string>();
    const storage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
    };
    expect(loadUnit(storage)).toBe("kn");
    saveUnit("kmh", storage);
    expect(loadUnit(storage)).toBe("kmh");
    store.set("superhet.ais.units.v1", "furlongs");
    expect(loadUnit(storage)).toBe("kn");
    expect(SPEED_UNITS).toEqual(["kn", "kmh"]);
  });
});

describe("history reply", () => {
  it("parses a seen vessel and ignores the rest", () => {
    expect(parseHistory({ v: 1, seen: false })).toBeNull();
    expect(parseHistory(null)).toBeNull();
    expect(parseHistory({ seen: true, events: 3 })).toBeNull();
    expect(
      parseHistory({
        v: 1,
        seen: true,
        events: 4,
        days: 3,
        first_ms: 10,
        last_ms: 20,
        names: [{ name: "EVER GIVEN", events: 3, last_ms: 20 }, { name: "" }, 5],
      }),
    ).toEqual({
      events: 4,
      days: 3,
      firstMs: 10,
      lastMs: 20,
      names: [{ name: "EVER GIVEN", events: 3, lastMs: 20 }],
    });
  });
});
