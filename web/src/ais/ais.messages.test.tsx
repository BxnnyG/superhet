import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { describeEvent } from "../decoders/render";
import { parseEvent, type DecoderEvent } from "../decoders/events";
import { sortVessels } from "./filters";
import { metRows } from "./messageText";
import { inDistress, isBeaconTest, remoteSites, safetyTexts, vessels } from "./model";
import { EVER_GIVEN, NOW, report } from "./testing";
import { VesselPanel } from "./VesselPanel";

let nextId = 10_000;
const message = (agoMs: number, data: Record<string, unknown>): DecoderEvent => {
  const e = parseEvent({
    id: nextId++,
    ts_ms: NOW - agoMs,
    device: "dev0",
    vfo: 1,
    freq_hz: 162_000_000,
    mode: null,
    kind: "ais.message",
    source: "org.superhet.decoder.ais",
    value: "",
    meta: { instance: "i-1", data: { summary: "x", ...data } },
  });
  if (!e) throw new Error("fixture");
  return e;
};

const SAFETY = message(1000, {
  mmsi: 244670316,
  msg_type: 14,
  safety: true,
  text: "MAN OVERBOARD",
});
const MET = message(2000, {
  mmsi: 992611190,
  msg_type: 8,
  dac: 1,
  fid: 31,
  app: "Weather and water data",
  met: { lat: 54.41118, lon: 18.77667, temperature_c: 1.4, pressure_hpa: 1013 },
});

describe("AIS binary and safety messages", () => {
  const events = [report(5000, EVER_GIVEN), SAFETY, SAFETY, MET];

  it("adds them to the vessels and places a weather station by its report", () => {
    const list = vessels(events, NOW);
    const ship = list.find((v) => v.mmsi === 244670316);
    expect(ship?.safety.map((t) => t.text)).toEqual(["MAN OVERBOARD"]);
    const station = list.find((v) => v.mmsi === 992611190);
    expect([station?.cls, station?.lat, station?.weather[0]?.data.temperature_c]).toEqual([
      "aton",
      54.41118,
      1.4,
    ]);
    expect(safetyTexts(events)).toHaveLength(1);
  });

  it("shows the new details, distance and signal in the panel", () => {
    const [v] = vessels(
      [
        report(1000, {
          ...EVER_GIVEN,
          signal_db: -23.5,
          accuracy_high: true,
          raim: false,
          epfd: "GPS",
          ais_version: 2,
          maneuver: true,
        }),
        SAFETY,
      ],
      NOW,
    );
    if (!v) throw new Error("vessel");
    render(
      <VesselPanel
        v={v}
        nowMs={NOW}
        unit="kn"
        onUnit={() => {}}
        onClose={() => {}}
        receiver={{ lat: 52, lon: 4 }}
        api={{ history: () => Promise.resolve(null) }}
      />,
    );
    const panel = screen.getByTestId("ais-details");
    for (const text of ["MAN OVERBOARD", "-23.5 dB", "Better than 10 m", "GPS", "Engaged", "km "]) {
      expect(panel).toHaveTextContent(text);
    }
  });

  it("marks safety messages and distress beacons", () => {
    expect(describeEvent(SAFETY).tone).toBe("danger");
    expect(describeEvent(SAFETY).detail).toBe("MAN OVERBOARD");
    expect(describeEvent(MET).detail).toContain("Air temperature 1.4 °C");
    const raw = describeEvent(message(1, { mmsi: 1, msg_type: 8, dac: 366, fid: 56, data: "ab" }));
    expect(raw.detail).toBe("DAC 366 FI 56: ab");
    expect(inDistress({ status: null, mmsi: 972000001 })).toBe(true);
    // A beacon under test is not an alarm.
    expect(inDistress({ status: 15, mmsi: 970000001 })).toBe(false);
    expect(isBeaconTest({ status: 15, mmsi: 970000001 })).toBe(true);
    expect(inDistress({ status: 14, mmsi: 244670316 })).toBe(true);
    expect(inDistress({ status: 0, mmsi: 244670316 })).toBe(false);
  });

  it("keeps weather of different places apart and off the sender's own position", () => {
    const at = (agoMs: number, mmsi: number, lat: number, temperature_c: number) =>
      message(agoMs, { mmsi, msg_type: 8, met: { lat, lon: 11, temperature_c } });
    const [sender] = vessels([at(3000, 2655000, 57, 1), at(2000, 2655000, 58, 2)], NOW);
    expect(sender?.lat).toBeNull();
    expect(sender?.weather.map((w) => [w.lat, w.data.temperature_c])).toEqual([
      [58, 2],
      [57, 1],
    ]);
    const base = report(5000, { mmsi: 2655000, class: "base", lat: 57.7, lon: 11.9 });
    const [v] = vessels([base, at(1000, 2655000, 58, 2)], NOW);
    if (!v) throw new Error("vessel");
    expect(v.lat).toBe(57.7);
    expect(remoteSites(v)).toHaveLength(1);
    render(
      <VesselPanel
        v={v}
        nowMs={NOW}
        unit="kn"
        onUnit={() => {}}
        onClose={() => {}}
        api={{ history: () => Promise.resolve(null) }}
      />,
    );
    expect(screen.getByRole("region", { name: /^Weather at 58/ })).toHaveTextContent(
      "Measured away from this station",
    );
    expect(screen.queryByRole("region", { name: "Weather and water" })).toBeNull();
  });

  it("drops the manoeuvre and off-position flags once a report no longer has them", () => {
    const [v] = vessels(
      [
        report(2000, { ...EVER_GIVEN, maneuver: true, off_position: true }),
        report(1000, EVER_GIVEN),
      ],
      NOW,
    );
    expect([v?.maneuver, v?.offPosition]).toEqual([null, null]);
  });

  it("sorts by distance and leaves unknown values out", () => {
    const list = vessels(events, NOW);
    expect(sortVessels(list, "distance", { lat: 54.4, lon: 18.7 })[0]?.mmsi).toBe(992611190);
    expect(metRows({})).toEqual([]);
  });
});
