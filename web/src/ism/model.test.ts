import { describe, expect, it } from "vitest";
import { parseEvent, type DecoderEvent } from "../decoders/events";
import { MAX_POINTS, MAX_SENSORS, SENSOR_DROP_MS, sensors } from "./model";

const NOW = 1_800_000_000_000;
let nextId = 0;

function reading(data: Record<string, unknown>, tsMs = NOW): DecoderEvent {
  const e = parseEvent({
    id: ++nextId,
    ts_ms: tsMs,
    device: "dev0",
    kind: "rtl433.reading",
    source: "org.superhet.decoder.rtl433",
    value: "x",
    meta: { data },
  });
  if (!e) throw new Error("fixture");
  return e;
}

describe("sensors", () => {
  it("keeps the current value of every quantity and its history", () => {
    const list = sensors(
      [
        reading({ model: "WS", id: 1, wind_avg_km_h: 5, rssi: -3, snr: 20 }, NOW - 1000),
        reading({ model: "WS", id: 1, temperature_C: 20, battery_ok: 0 }, NOW - 500),
        reading({ model: "WS", id: 1, temperature_C: 21.5, battery_ok: 1, freq: 433.9 }, NOW),
      ],
      NOW,
    );
    expect(list).toHaveLength(1);
    const s = list[0];
    expect(s?.readings).toBe(3);
    expect(s?.battery).toEqual({ low: false, text: "ok" });
    expect([s?.rssi, s?.snr, s?.freqMhz]).toEqual([-3, 20, 433.9]);
    expect(s?.quantities.map((q) => [q.label, q.text, q.history.length])).toEqual([
      ["Temperature", "21.5 °C", 2],
      ["Wind", "5 km/h", 1],
    ]);
  });

  it("never merges a new id or another channel into an existing sensor", () => {
    const list = sensors(
      [
        reading({ model: "T", id: 1, channel: 1 }),
        reading({ model: "T", id: 2, channel: 1 }),
        reading({ model: "T", id: 1, channel: 2 }),
        reading({ model: "T" }),
      ],
      NOW,
    );
    expect(list).toHaveLength(4);
  });

  it("renders events stored before levels were reported", () => {
    const [s] = sensors([reading({ model: "Old", id: 3, humidity: 40 })], NOW);
    expect(s?.rssi).toBeNull();
    expect(s?.quantities[0]?.text).toBe("40 %");
  });

  it("reads a fraction as a charge level and warns only when it is low", () => {
    const of = (battery_ok: unknown) =>
      sensors([reading({ model: "B", battery_ok })], NOW)[0]?.battery;
    expect(of(0.889)).toEqual({ low: false, text: "ok 89 %" });
    expect(of(0.5)).toEqual({ low: false, text: "ok 50 %" });
    expect(of(0.1)).toEqual({ low: true, text: "low 10 %" });
    expect(of(0)).toEqual({ low: true, text: "low" });
    expect(of(false)).toEqual({ low: true, text: "low" });
    expect(of("?")).toBeNull();
  });

  it("drops old sensors and caps sensors and history", () => {
    expect(sensors([reading({ model: "T" }, NOW - SENSOR_DROP_MS - 1)], NOW)).toEqual([]);
    const many = Array.from({ length: MAX_SENSORS + 5 }, (_, i) =>
      reading({ model: "TPMS", id: i }, NOW - i),
    );
    const list = sensors(many, NOW);
    expect(list).toHaveLength(MAX_SENSORS);
    expect(list[0]?.id).toBe("0");
    const long = Array.from({ length: MAX_POINTS + 10 }, (_, i) =>
      reading({ model: "T", temperature_C: i }, NOW - 1000 + i),
    );
    expect(sensors(long, NOW)[0]?.quantities[0]?.history).toHaveLength(MAX_POINTS);
  });
});
