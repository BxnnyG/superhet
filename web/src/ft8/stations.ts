// Stations heard in FT8 / FT4 / WSPR, one row per callsign and band, aggregated from the decoder
// events. Pure; the table and the map draw what comes out. No country lookup: the prefix tables
// that exist do not come with a licence that clearly allows shipping them.

import { bearingDeg, distanceKm, type Point } from "../adsb/geo";
import type { DecoderEvent } from "../decoders/events";
import { eventData } from "../decoders/render";
import { FT8_MESSAGE, WSPR_SPOT, gridCentre, type Ft8Mode } from "./model";

/** Rows kept (newest heard first). */
export const MAX_STATIONS = 500;
/** A station not heard for this long is drawn faded. */
export const STATION_STALE_MS = 15 * 60_000;
/** A station not heard for this long is left out. */
export const STATION_DROP_MS = 24 * 3_600_000;

const BANDS: readonly (readonly [name: string, lowMhz: number, highMhz: number])[] = [
  ["160 m", 1.8, 2],
  ["80 m", 3.5, 4],
  ["60 m", 5.2, 5.5],
  ["40 m", 7, 7.3],
  ["30 m", 10.1, 10.15],
  ["20 m", 14, 14.35],
  ["17 m", 18.068, 18.168],
  ["15 m", 21, 21.45],
  ["12 m", 24.89, 24.99],
  ["10 m", 28, 29.7],
  ["6 m", 50, 54],
  ["4 m", 69.9, 70.5],
  ["2 m", 144, 148],
];

export function bandOf(hz: number | null): string | null {
  if (hz === null) return null;
  const mhz = hz / 1e6;
  return BANDS.find(([, low, high]) => mhz >= low && mhz <= high)?.[0] ?? null;
}

export interface Station {
  key: string;
  callsign: string;
  band: string | null;
  /** Latest decode. */
  snr: number | null;
  offsetHz: number | null;
  message: string | null;
  /** The latest message is a general call. */
  cq: boolean;
  report: string | null;
  signoff: string | null;
  lowConfidence: boolean;
  apriori: boolean;
  powerDbm: number | null;
  drift: number | null;
  /** Latest locator heard from the station (most messages carry none). */
  grid: string | null;
  bestSnr: number | null;
  lastMs: number;
  count: number;
  distanceKm: number | null;
  bearing: number | null;
}

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);

/** Report and sign-off of events stored before the adapter split them out. */
function exchange(message: string | null, to: string | null): [string | null, string | null] {
  const third = to === null ? undefined : message?.split(/\s+/)[2];
  if (third === undefined) return [null, null];
  return [/^R?[+-]\d\d$/.test(third) ? third : null, /^(RRR|RR73|73)$/.test(third) ? third : null];
}

export function stations(
  events: readonly DecoderEvent[],
  mode: Ft8Mode,
  receiver: Point | null,
  nowMs: number = Date.now(),
): Station[] {
  const kind = mode === "wspr" ? WSPR_SPOT : FT8_MESSAGE;
  const sorted = events
    .filter((e) => e.kind === kind && eventData(e).mode === mode)
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);
  const byKey = new Map<string, Station>();
  for (const e of sorted) {
    const d = eventData(e);
    const callsign = str(d.callsign);
    // "..." is a hashed call the decoder could not resolve.
    if (callsign === null || callsign === "...") continue;
    const band = bandOf(num(d.rf_hz) ?? num(d.dial_hz) ?? e.freqHz);
    const key = `${callsign}|${band ?? ""}`;
    const before = byKey.get(key);
    const message = str(d.message);
    const [report, signoff] = exchange(message, str(d.to));
    const snr = num(d.snr);
    byKey.set(key, {
      key,
      callsign,
      band,
      snr,
      offsetHz: num(d.freq_hz),
      message,
      cq: d.cq === true,
      report: str(d.report) ?? report,
      signoff: str(d.signoff) ?? signoff,
      lowConfidence: d.low_confidence === true,
      apriori: num(d.ap) !== null,
      powerDbm: num(d.power_dbm),
      drift: num(d.drift),
      grid: str(d.grid) ?? before?.grid ?? null,
      bestSnr: snr === null ? (before?.bestSnr ?? null) : Math.max(snr, before?.bestSnr ?? snr),
      lastMs: e.tsMs,
      count: (before?.count ?? 0) + 1,
      distanceKm: null,
      bearing: null,
    });
  }
  return [...byKey.values()]
    .filter((s) => nowMs - s.lastMs <= STATION_DROP_MS)
    .sort((a, b) => b.lastMs - a.lastMs)
    .slice(0, MAX_STATIONS)
    .map((s) => {
      const centre = s.grid === null ? null : gridCentre(s.grid);
      if (receiver === null || centre === null) return s;
      const at = { lat: centre[0], lon: centre[1] };
      return { ...s, distanceKm: distanceKm(receiver, at), bearing: bearingDeg(receiver, at) };
    });
}

export type StationSort = "newest" | "snr" | "distance";

export function sortStations(list: readonly Station[], sort: StationSort): Station[] {
  const by = (s: Station): number =>
    sort === "newest" ? s.lastMs : sort === "snr" ? (s.snr ?? -999) : (s.distanceKm ?? -1);
  return [...list].sort((a, b) => by(b) - by(a) || b.lastMs - a.lastMs);
}
