// APRS stations for the map, built from decoder events (history from the database plus the live
// feed): the last position and the track per station, joined with what its other packets say
// (status, weather, telemetry, messages). Pure; the map draws what comes out.

import type { DecoderEvent } from "../decoders/events";
import { eventData } from "../decoders/render";
import { NO_DEF, addDefinition, rec, type TelemetryDef } from "./aprsText";

/** Messages kept per station. */
export const MAX_MESSAGES = 8;
/** Positions kept per station for its track. */
export const MAX_TRACK = 60;
/** A station not heard for this long is drawn faded. */
export const STALE_AFTER_MS = 30 * 60_000;
/** A station not heard for this long is left off the map. */
export const DROP_AFTER_MS = 6 * 3_600_000;

export interface TrackPoint {
  lat: number;
  lon: number;
  tsMs: number;
}

export interface AprsMessage {
  /** "in": addressed to the station; "out": sent by it. */
  dir: "in" | "out";
  peer: string;
  text: string;
  /** "ack", "rej", "bulletin", "weather alert" or null. */
  kind: string | null;
  tsMs: number;
}

export interface AprsStation {
  /** Callsign, or the object/item name. */
  id: string;
  /** Callsign of the sender when `id` is an object name. */
  via: string | null;
  lat: number;
  lon: number;
  /** Symbol table and code, "/>"; null if the packet had none. */
  symbol: string | null;
  comment: string | null;
  course: number | null;
  speedKn: number | null;
  altitudeM: number | null;
  path: string[];
  /** A killed object is not live any more. */
  live: boolean;
  lastHeardMs: number;
  packets: number;
  /** Oldest first, one point per distinct position. */
  track: TrackPoint[];
  /** Latest status report. */
  status: string | null;
  /** Maidenhead locator of a status report. */
  grid: string | null;
  /** Latest weather data and when it arrived. */
  weather: { data: Record<string, unknown>; tsMs: number } | null;
  telemetry: { data: Record<string, unknown>; tsMs: number } | null;
  telemetryDef: TelemetryDef;
  /** Newest first. */
  messages: AprsMessage[];
  /** The radio or software the packets name. */
  device: string | null;
  phg: Record<string, unknown> | null;
  rangeKm: number | null;
  ambiguity: number | null;
  /** Mic-E message, e.g. "En Route". */
  miceStatus: string | null;
  /** When the station last reported an emergency that no later position has cleared. */
  emergencyMs: number | null;
  /** The gateway that relayed the latest packet from another network. */
  gateway: string | null;
}

const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);

/**
 * One entry per station that has sent a position. `events` may be in any order (the log is
 * newest first, the live feed prepends). Packets without a position add to their station.
 */
export function aprsStations(
  events: readonly DecoderEvent[],
  nowMs: number = Date.now(),
): AprsStation[] {
  return allStations(events)
    .filter((s) => !Number.isNaN(s.lat) && nowMs - s.lastHeardMs <= DROP_AFTER_MS)
    .sort((a, b) => b.lastHeardMs - a.lastHeardMs);
}

/** Stations in an emergency, newest first, with or without a position (`lat` is NaN then). */
export function aprsEmergencies(
  events: readonly DecoderEvent[],
  nowMs: number = Date.now(),
): AprsStation[] {
  return allStations(events)
    .filter((s) => s.emergencyMs !== null && nowMs - s.lastHeardMs <= DROP_AFTER_MS)
    .sort((a, b) => b.lastHeardMs - a.lastHeardMs);
}

function allStations(events: readonly DecoderEvent[]): AprsStation[] {
  const sorted = events
    .filter((e) => e.kind === "aprs.packet")
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);
  const byId = new Map<string, AprsStation>();
  const station = (id: string): AprsStation => {
    let s = byId.get(id);
    if (s === undefined) {
      s = {
        id,
        via: null,
        lat: NaN,
        lon: NaN,
        symbol: null,
        comment: null,
        course: null,
        speedKn: null,
        altitudeM: null,
        path: [],
        live: true,
        lastHeardMs: 0,
        packets: 0,
        track: [],
        status: null,
        grid: null,
        weather: null,
        telemetry: null,
        telemetryDef: NO_DEF,
        messages: [],
        device: null,
        phg: null,
        rangeKm: null,
        ambiguity: null,
        miceStatus: null,
        emergencyMs: null,
        gateway: null,
      };
      byId.set(id, s);
    }
    return s;
  };
  const note = (s: AprsStation, message: AprsMessage) => {
    s.messages.unshift(message);
    if (s.messages.length > MAX_MESSAGES) s.messages.pop();
  };
  for (const e of sorted) {
    const d = eventData(e);
    // A packet relayed by a gateway belongs to its original sender.
    const inner = str(rec(d.third_party)?.source);
    const source = inner ?? str(d.source);
    if (source === null) continue;
    const name = str(d.name);
    const s = station(name ?? source);
    s.packets += 1;
    s.lastHeardMs = e.tsMs;
    s.gateway = inner === null ? null : str(d.source);
    s.device = str(d.device) ?? s.device;
    const lat = num(d.lat);
    const lon = num(d.lon);
    const hasPosition =
      lat !== null && lon !== null && lat >= -90 && lat <= 90 && lon >= -180 && lon <= 180;
    if (d.emergency === true) s.emergencyMs = e.tsMs;
    else if (hasPosition) s.emergencyMs = null;
    s.status = str(d.status) ?? s.status;
    s.grid = str(d.grid) ?? s.grid;
    const weather = rec(d.weather);
    if (weather !== null) s.weather = { data: weather, tsMs: e.tsMs };
    const telemetry = rec(d.telemetry);
    if (telemetry !== null) s.telemetry = { data: telemetry, tsMs: e.tsMs };

    const addressee = str(d.addressee);
    const text = str(d.message);
    if (addressee !== null && d.telemetry_def !== undefined) {
      // Definitions describe the addressee's channels (usually the sender itself).
      const target = station(addressee);
      target.telemetryDef = addDefinition(target.telemetryDef, d.telemetry_def);
    } else if (addressee !== null && text !== null) {
      const kind = str(d.message_kind);
      note(s, { dir: "out", peer: addressee, text, kind, tsMs: e.tsMs });
      if (addressee !== source)
        note(station(addressee), { dir: "in", peer: source, text, kind, tsMs: e.tsMs });
    }

    if (!hasPosition) continue;
    s.lat = lat;
    s.lon = lon;
    s.path = Array.isArray(d.path) ? d.path.filter((x): x is string => typeof x === "string") : [];
    s.via = name === null ? null : source;
    s.symbol = str(d.symbol) ?? s.symbol;
    s.comment = str(d.comment);
    s.course = num(d.course);
    s.speedKn = num(d.speed_kn);
    s.altitudeM = num(d.altitude_m);
    s.phg = rec(d.phg) ?? s.phg;
    s.rangeKm = num(d.range_km) ?? s.rangeKm;
    s.ambiguity = num(d.ambiguity);
    s.miceStatus = str(d.mice_status);
    s.live = d.live !== false;
    const last = s.track[s.track.length - 1];
    if (last === undefined || last.lat !== lat || last.lon !== lon) {
      s.track.push({ lat, lon, tsMs: e.tsMs });
      if (s.track.length > MAX_TRACK) s.track.shift();
    }
  }
  return [...byId.values()];
}

/** 1 for a station heard recently, 0.45 once it is stale. */
export function stationOpacity(s: AprsStation, nowMs: number): number {
  return nowMs - s.lastHeardMs > STALE_AFTER_MS ? 0.45 : 1;
}

/** "3 min ago", "just now". */
export function heardAgo(s: AprsStation, nowMs: number): string {
  const secs = Math.max(0, Math.round((nowMs - s.lastHeardMs) / 1000));
  if (secs < 10) return "just now";
  if (secs < 60) return `${secs} s ago`;
  const min = Math.floor(secs / 60);
  if (min < 60) return `${min} min ago`;
  const h = Math.floor(min / 60);
  return h < 24 ? `${h} h ${min % 60} min ago` : `${Math.floor(h / 24)} d ago`;
}
