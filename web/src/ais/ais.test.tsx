import { describe, expect, it } from "vitest";
import { describeEvent } from "../decoders/render";
import { NOW, report } from "./testing";
import {
  DROP_AFTER_MS,
  MAX_TRACK,
  STALE_AFTER_MS,
  displayName,
  formatSpeed,
  groupOf,
  heardAgo,
  matches,
  pointing,
  positioned,
  vesselOpacity,
  vessels,
} from "./model";

describe("vessels", () => {
  it("keeps the newest picture and the track, whatever the event order", () => {
    const events = [
      report(1000, { mmsi: 244670316, lat: 52.1, lon: 4.2, sog_kn: 12.3, cog_deg: 270 }),
      report(3000, { mmsi: 244670316, lat: 52.0, lon: 4.1, name: "EVER GIVEN", ship_type: 70 }),
      report(2000, { mmsi: 244670316, lat: 52.0, lon: 4.1 }),
    ];
    const [v, ...rest] = vessels(events, NOW);
    expect(rest).toEqual([]);
    expect(v?.name).toBe("EVER GIVEN");
    expect([v?.lat, v?.lon, v?.sogKn, v?.cogDeg]).toEqual([52.1, 4.2, 12.3, 270]);
    expect(v?.reports).toBe(3);
    // The repeated position adds no track point.
    expect(v?.track.map((p) => [p.lat, p.lon])).toEqual([
      [52.0, 4.1],
      [52.1, 4.2],
    ]);
  });

  it("lists vessels without a position but does not draw them", () => {
    const list = vessels([report(1000, { mmsi: 211000001, name: "NO FIX" })], NOW);
    expect(list).toHaveLength(1);
    expect(positioned(list)).toEqual([]);
  });

  it("ignores broken events and other kinds", () => {
    const events = [
      report(1000, { mmsi: 0, lat: 1, lon: 1 }),
      report(1000, { lat: 1, lon: 1 }),
      report(1000, { mmsi: 211000002, lat: 95, lon: 1 }),
    ];
    const list = vessels(events, NOW);
    expect(list.map((v) => v.mmsi)).toEqual([211000002]);
    expect(positioned(list)).toEqual([]);
  });

  it("caps the track and drops vessels that were not heard for hours", () => {
    const events = Array.from({ length: MAX_TRACK + 10 }, (_, i) =>
      report(60_000 + (MAX_TRACK + 10 - i) * 1000, { mmsi: 1, lat: 50 + i / 1000, lon: 8 }),
    );
    expect(vessels(events, NOW)[0]?.track).toHaveLength(MAX_TRACK);
    expect(vessels([report(DROP_AFTER_MS + 1, { mmsi: 2, lat: 1, lon: 1 })], NOW)).toEqual([]);
  });

  it("keeps what an older event knew when the newest does not", () => {
    const [v] = vessels(
      [
        report(5000, { mmsi: 3, name: "OLD NAME", destination: "HAMBURG", lat: 1, lon: 1 }),
        report(1000, { mmsi: 3, lat: 1.1, lon: 1.1 }),
      ],
      NOW,
    );
    expect([v?.name, v?.destination]).toEqual(["OLD NAME", "HAMBURG"]);
  });
});

describe("symbols and text", () => {
  it("groups by ship type and station class", () => {
    const g = (cls: "A" | "B" | "base" | "aton" | "sar", shipType: number | null) =>
      groupOf({ cls, shipType });
    expect(g("A", 70)).toBe("cargo");
    expect(g("A", 84)).toBe("tanker");
    expect(g("A", 69)).toBe("passenger");
    expect(g("B", 30)).toBe("fishing");
    expect(g("B", 36)).toBe("sailing");
    expect(g("B", 37)).toBe("pleasure");
    expect(g("A", 52)).toBe("tug");
    expect(g("A", 51)).toBe("special");
    expect(g("A", 45)).toBe("highspeed");
    expect(g("A", null)).toBe("other");
    expect(g("base", null)).toBe("base");
    expect(g("aton", 14)).toBe("aton");
    expect(g("sar", null)).toBe("sar");
  });

  it("points to the heading, else the course, and is a dot at rest", () => {
    expect(pointing({ headingDeg: 90, cogDeg: 80, sogKn: 5 })).toBe(90);
    expect(pointing({ headingDeg: null, cogDeg: 80, sogKn: 5 })).toBe(80);
    expect(pointing({ headingDeg: null, cogDeg: 80, sogKn: 0.1 })).toBeNull();
    expect(pointing({ headingDeg: 90, cogDeg: null, sogKn: 0 })).toBe(90);
  });

  it("writes speeds in knots and km/h", () => {
    expect(formatSpeed(12.3)).toBe("12.3 kn · 22.8 km/h");
    expect(formatSpeed(null)).toBeNull();
  });

  it("names a vessel by name, callsign or MMSI and searches all of them", () => {
    expect(displayName({ name: "ANNA", callsign: "DA1", mmsi: 1 })).toBe("ANNA");
    expect(displayName({ name: null, callsign: "DA1", mmsi: 1 })).toBe("DA1");
    expect(displayName({ name: null, callsign: null, mmsi: 211000001 })).toBe("211000001");
    const [v] = vessels(
      [report(0, { mmsi: 211000001, name: "ANNA", callsign: "DA1", destination: "KIEL", imo: 9 })],
      NOW,
    );
    if (v === undefined) throw new Error("fixture");
    for (const q of ["anna", "211000", "da1", "kiel", "9", ""]) expect(matches(v, q)).toBe(true);
    expect(matches(v, "hamburg")).toBe(false);
  });

  it("fades stale vessels and says when they were heard", () => {
    expect(vesselOpacity({ lastHeardMs: NOW - 1000 }, NOW)).toBe(1);
    expect(vesselOpacity({ lastHeardMs: NOW - STALE_AFTER_MS - 1 }, NOW)).toBe(0.45);
    expect(heardAgo({ lastHeardMs: NOW - 5000 }, NOW)).toBe("just now");
    expect(heardAgo({ lastHeardMs: NOW - 120_000 }, NOW)).toBe("2 min ago");
  });
});

describe("the log row", () => {
  it("describes a report with name, type, speed in both units and destination", () => {
    const e = report(0, {
      mmsi: 244670316,
      name: "EVER GIVEN",
      ship_type_text: "Cargo",
      sog_kn: 12.3,
      cog_deg: 270.4,
      destination: "NLRTM",
      lat: 52.0123,
      lon: 4.1234,
      status_text: "Under way using engine",
    });
    const v = describeEvent(e);
    expect(v.label).toBe("AIS");
    expect(v.headline).toBe("EVER GIVEN");
    expect(v.tags).toEqual(["244670316", "Cargo"]);
    expect(v.detail).toBe("12.3 kn · 22.8 km/h 270° → NLRTM");
    expect(v.fields.find((f) => f.label === "Position")?.value).toBe("52.01230, 4.12340");
    expect(v.link?.href).toContain("openstreetmap.org");
  });

  it("labels aids to navigation", () => {
    const v = describeEvent(
      report(0, {
        mmsi: 992111000,
        class: "aton",
        name: "FAIRWAY 3",
        aton_type_text: "Port hand mark",
      }),
    );
    expect(v.label).toBe("AtoN");
    expect(v.tags).toContain("Port hand mark");
  });
});

describe("what the panel needs from the events", () => {
  it("takes the reference point, the rate of turn and the message types", () => {
    const [v] = vessels(
      [
        report(9000, {
          mmsi: 5,
          lat: 1,
          lon: 1,
          sog_kn: 4,
          msg_types: [1],
          messages: 3,
          dim_bow_m: 300,
          dim_stern_m: 100,
          dim_port_m: 20,
          dim_starboard_m: 38,
        }),
        report(1000, {
          mmsi: 5,
          lat: 1.1,
          lon: 1.1,
          sog_kn: 9,
          rot_deg_min: 6.5,
          msg_types: [1, 5],
          messages: 9,
          length_m: 400,
          beam_m: 58,
        }),
      ],
      NOW,
    );
    // The exact reference point is not replaced by the guess from length and beam.
    expect(v?.dims).toEqual({ bow: 300, stern: 100, port: 20, starboard: 38, exact: true });
    expect(v?.rotDegMin).toBe(6.5);
    expect(v?.msgTypes).toEqual([1, 5]);
    expect(v?.messages).toBe(9);
    expect(v?.firstHeardMs).toBe(NOW - 9000);
    expect(v?.lastPositionMs).toBe(NOW - 1000);
    // The speed of each position goes with it, for the colour of the track.
    expect(v?.track.map((p) => p.sogKn)).toEqual([4, 9]);
  });

  it("assumes the antenna amidships when only length and beam are known", () => {
    const [v] = vessels([report(1000, { mmsi: 6, length_m: 30, beam_m: 8 })], NOW);
    expect(v?.dims).toEqual({ bow: 15, stern: 15, port: 4, starboard: 4, exact: false });
    expect(vessels([report(1000, { mmsi: 7 })], NOW)[0]?.dims).toBeNull();
  });
});
