// Sensors heard by rtl_433, aggregated from `rtl433.reading` events (history plus live feed).
// Pure: the dashboard only draws what comes out. A sensor is exactly (model, id, channel); a
// sensor that picks a new id after a battery change is a new sensor, never merged by guessing.

import type { DecoderEvent } from "../decoders/events";
import { eventData, READINGS } from "../decoders/render";

/** Sensors kept (newest heard first). */
export const MAX_SENSORS = 200;
/** Points kept per sensor and quantity for the history chart. */
export const MAX_POINTS = 200;
/** A sensor not heard for this long is drawn faded. */
export const SENSOR_STALE_MS = 3_600_000;
/** A sensor not heard for this long is left off the dashboard. */
export const SENSOR_DROP_MS = 7 * 24 * 3_600_000;

export interface Point {
  tsMs: number;
  value: number;
}

export interface Quantity {
  key: string;
  label: string;
  /** Latest value, formatted with its unit. */
  text: string;
  latest: Point;
  /** Oldest first. */
  history: Point[];
}

export interface Sensor {
  key: string;
  model: string;
  id: string | null;
  channel: string | null;
  /** The latest value per quantity: sensors may split them over several message types. */
  quantities: Quantity[];
  batteryOk: boolean | null;
  /** Level and frequency of the latest transmission that carried them. */
  rssi: number | null;
  snr: number | null;
  noise: number | null;
  freqMhz: number | null;
  modulation: string | null;
  protocol: number | null;
  lastSeenMs: number;
  readings: number;
}

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const scalar = (v: unknown): string | null =>
  typeof v === "number" || (typeof v === "string" && v !== "") ? String(v) : null;

export function sensors(events: readonly DecoderEvent[], nowMs: number = Date.now()): Sensor[] {
  const sorted = events
    .filter((e) => e.kind === "rtl433.reading")
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);
  const byKey = new Map<string, { sensor: Sensor; quantities: Map<string, Quantity> }>();
  for (const e of sorted) {
    const d = eventData(e);
    const model = scalar(d.model);
    if (model === null) continue;
    const id = scalar(d.id);
    const channel = scalar(d.channel);
    const key = JSON.stringify([model, id, channel]);
    let entry = byKey.get(key);
    if (entry === undefined) {
      entry = {
        sensor: {
          key,
          model,
          id,
          channel,
          quantities: [],
          batteryOk: null,
          rssi: null,
          snr: null,
          noise: null,
          freqMhz: null,
          modulation: null,
          protocol: null,
          lastSeenMs: e.tsMs,
          readings: 0,
        },
        quantities: new Map(),
      };
      byKey.set(key, entry);
    }
    const s = entry.sensor;
    s.readings += 1;
    s.lastSeenMs = e.tsMs;
    if (typeof d.battery_ok === "boolean" || typeof d.battery_ok === "number") {
      s.batteryOk = Number(d.battery_ok) === 1;
    }
    s.rssi = num(d.rssi) ?? s.rssi;
    s.snr = num(d.snr) ?? s.snr;
    s.noise = num(d.noise) ?? s.noise;
    s.freqMhz = num(d.freq) ?? num(d.freq1) ?? s.freqMhz;
    s.modulation = scalar(d.mod) ?? s.modulation;
    s.protocol = num(d.protocol) ?? s.protocol;
    for (const [field, label, format] of READINGS) {
      const value = num(d[field]);
      if (value === null) continue;
      const point = { tsMs: e.tsMs, value };
      let q = entry.quantities.get(field);
      if (q === undefined) {
        q = { key: field, label, text: "", latest: point, history: [] };
        entry.quantities.set(field, q);
      }
      q.text = format(value);
      q.latest = point;
      q.history.push(point);
      if (q.history.length > MAX_POINTS) q.history.shift();
    }
  }
  return [...byKey.values()]
    .filter(({ sensor }) => nowMs - sensor.lastSeenMs <= SENSOR_DROP_MS)
    .sort((a, b) => b.sensor.lastSeenMs - a.sensor.lastSeenMs)
    .slice(0, MAX_SENSORS)
    .map(({ sensor, quantities }) => ({
      ...sensor,
      quantities: READINGS.flatMap(([field]) => quantities.get(field) ?? []),
    }));
}
