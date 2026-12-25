// AIS ships (org.superhet.decoder.ais, docs/plugins-ais.md): the vessels for the map and the list,
// built from the plugin's `ais.vessel` events (history from the database plus the live feed). One
// event carries everything the decoder knew about a vessel when it was written, so the newest
// event per MMSI is the picture and the older ones give the track. `ais.message` events add the
// weather, inland data and safety texts. Pure; the map draws what comes out.

import { distanceKm } from "../adsb/geo";
import type { DecoderEvent } from "../decoders/events";
import { eventData } from "../decoders/render";
import { rec } from "../digital/aprsText";
import { AIS_MESSAGE, AIS_PLUGIN_ID, AIS_VESSEL, KMH_PER_KN, formatSpeed } from "./format";
import { mmsiKind } from "./mid";

export { AIS_PLUGIN_ID, AIS_VESSEL, KMH_PER_KN, formatSpeed };

/** Positions kept per vessel for its track. */
export const MAX_TRACK = 60;
/** Weather sites kept per sender. */
export const MAX_SITES = 8;
/** A weather report measured this close to the sender is the sender's own. */
export const OWN_SITE_KM = 0.5;
/** Safety texts kept per vessel. */
export const MAX_SAFETY = 5;
/** A vessel not heard for this long is drawn faded. */
export const STALE_AFTER_MS = 10 * 60_000;
/** A vessel not heard for this long is left off the map and the list. */
export const DROP_AFTER_MS = 3 * 3_600_000;

/** Kind of station: Class A / B transponder, shore base station, aid to navigation, SAR aircraft. */
export type VesselClass = "A" | "B" | "base" | "aton" | "sar";

/** What the symbol and colour show. */
export type VesselGroup =
  | "cargo"
  | "tanker"
  | "passenger"
  | "fishing"
  | "sailing"
  | "pleasure"
  | "tug"
  | "highspeed"
  | "special"
  | "other"
  | "base"
  | "aton"
  | "sar";

export const GROUP_LABEL: Record<VesselGroup, string> = {
  cargo: "Cargo",
  tanker: "Tanker",
  passenger: "Passenger",
  fishing: "Fishing",
  sailing: "Sailing",
  pleasure: "Pleasure craft",
  tug: "Tug / towing",
  highspeed: "High-speed craft",
  special: "Special craft (pilot, SAR, law enforcement, military ...)",
  other: "Other / unknown",
  base: "Base station",
  aton: "Aid to navigation",
  sar: "SAR aircraft",
};

export const GROUP_COLOR: Record<VesselGroup, string> = {
  cargo: "#34d399",
  tanker: "#f87171",
  passenger: "#60a5fa",
  fishing: "#fbbf24",
  sailing: "#c084fc",
  pleasure: "#f472b6",
  tug: "#fb923c",
  highspeed: "#22d3ee",
  special: "#e5e7eb",
  other: "#9ca3af",
  base: "#a78bfa",
  aton: "#facc15",
  sar: "#f43f5e",
};

export interface TrackPoint {
  lat: number;
  lon: number;
  tsMs: number;
  /** Speed over ground at this point, knots (colours the track). */
  sogKn: number | null;
}

/**
 * Where the antenna (the position reference point) sits in the hull: metres to the bow, stern,
 * port and starboard side (AIS dimensions A, B, C and D).
 */
export interface HullDims {
  bow: number;
  stern: number;
  port: number;
  starboard: number;
  /** False when only length and beam are known and the reference point is assumed amidships. */
  exact: boolean;
}

/** A safety related text (AIS types 12 and 14). */
export interface SafetyText {
  from: number;
  /** Null for a broadcast. */
  dest: number | null;
  text: string;
  tsMs: number;
}

/** The latest weather and water data a station sent from one measuring position. */
export interface WeatherSite {
  /** Where it was measured; null when the report does not say. */
  lat: number | null;
  lon: number | null;
  data: Record<string, unknown>;
  tsMs: number;
}

export interface Vessel {
  mmsi: number;
  cls: VesselClass;
  name: string | null;
  callsign: string | null;
  imo: number | null;
  /** AIS ship and cargo type (20 to 99). */
  shipType: number | null;
  /** The decoder's text for the ship type, or the aid-to-navigation type. */
  typeText: string | null;
  status: number | null;
  statusText: string | null;
  lat: number | null;
  lon: number | null;
  sogKn: number | null;
  cogDeg: number | null;
  headingDeg: number | null;
  altitudeM: number | null;
  destination: string | null;
  eta: string | null;
  draughtM: number | null;
  lengthM: number | null;
  beamM: number | null;
  dims: HullDims | null;
  /** Rate of turn, degrees per minute, positive to starboard. */
  rotDegMin: number | null;
  /** The mother ship of an auxiliary craft (MMSI 98...). */
  mothershipMmsi: number | null;
  /** AIS message types heard from this vessel, ascending (1 = class A position report ...). */
  msgTypes: number[];
  /** Messages the decoder counted for it since it started; null for older events. */
  messages: number | null;
  /** The first event of the loaded history (not the first time ever; see the history query). */
  firstHeardMs: number;
  /** When the last position arrived. */
  lastPositionMs: number | null;
  lastHeardMs: number;
  /** Events seen for this vessel (not messages: the decoder rations them). */
  reports: number;
  /** Oldest first, one point per distinct position. */
  track: TrackPoint[];
  accuracyHigh: boolean | null;
  raim: boolean | null;
  epfd: string | null;
  aisVersion: number | null;
  /** Special manoeuvre indicator engaged. */
  maneuver: boolean | null;
  /** UTC a base station reported. */
  utc: string | null;
  virtualAton: boolean | null;
  offPosition: boolean | null;
  /** Level of the last message, dB relative to the receiver's full scale. */
  signalDb: number | null;
  /** Weather and water data it sent, one per measuring position, newest first. */
  weather: WeatherSite[];
  inland: Record<string, unknown> | null;
  persons: number | null;
  /** Sent or addressed to it, newest first. */
  safety: SafetyText[];
}

const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const bool = (v: unknown): boolean | null => (typeof v === "boolean" ? v : null);
const CLASSES: readonly VesselClass[] = ["A", "B", "base", "aton", "sar"];

/**
 * One entry per vessel heard. `events` may be in any order (the log is newest first, the live feed
 * prepends). Vessels without a position are listed too, they just have nothing to draw.
 */
export function vessels(events: readonly DecoderEvent[], nowMs: number = Date.now()): Vessel[] {
  const sorted = events
    .filter((e) => e.kind === AIS_VESSEL)
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);
  const byMmsi = new Map<number, Vessel>();
  for (const e of sorted) {
    const d = eventData(e);
    const mmsi = num(d.mmsi);
    if (mmsi === null || !Number.isInteger(mmsi) || mmsi <= 0) continue;
    const lat = num(d.lat);
    const lon = num(d.lon);
    const valid =
      lat !== null && lon !== null && lat >= -90 && lat <= 90 && lon >= -180 && lon <= 180;
    const cls = CLASSES.find((c) => c === d.class) ?? "A";
    let v = byMmsi.get(mmsi);
    if (v === undefined) {
      v = emptyVessel(mmsi, cls, e.tsMs);
      byMmsi.set(mmsi, v);
    }
    v.reports += 1;
    v.cls = cls;
    v.lastHeardMs = e.tsMs;
    // Every event carries the merged picture, so a field the newest one lacks is unknown, but an
    // older event may have known it (the decoder restarted and forgot): keep what we had.
    v.name = str(d.name) ?? v.name;
    v.callsign = str(d.callsign) ?? v.callsign;
    v.imo = num(d.imo) ?? v.imo;
    v.shipType = num(cls === "aton" ? d.aton_type : d.ship_type) ?? v.shipType;
    v.typeText = str(cls === "aton" ? d.aton_type_text : d.ship_type_text) ?? v.typeText;
    v.status = num(d.status) ?? v.status;
    v.statusText = str(d.status_text) ?? v.statusText;
    v.destination = str(d.destination) ?? v.destination;
    v.eta = str(d.eta) ?? v.eta;
    v.draughtM = num(d.draught_m) ?? v.draughtM;
    v.lengthM = num(d.length_m) ?? v.lengthM;
    v.beamM = num(d.beam_m) ?? v.beamM;
    v.altitudeM = num(d.altitude_m) ?? v.altitudeM;
    const hull = hullOf(d);
    // An exact reference point is not replaced by a guess.
    if (hull !== null && (hull.exact || v.dims === null || !v.dims.exact)) v.dims = hull;
    v.messages = num(d.messages) ?? v.messages;
    v.accuracyHigh = bool(d.accuracy_high) ?? v.accuracyHigh;
    v.raim = bool(d.raim) ?? v.raim;
    v.epfd = str(d.epfd) ?? v.epfd;
    v.aisVersion = num(d.ais_version) ?? v.aisVersion;
    v.utc = str(d.utc) ?? v.utc;
    v.virtualAton = bool(d.virtual_aton) ?? v.virtualAton;
    v.signalDb = num(d.signal_db) ?? v.signalDb;
    v.mothershipMmsi = num(d.mothership_mmsi) ?? v.mothershipMmsi;
    if (Array.isArray(d.msg_types)) {
      for (const t of d.msg_types) {
        if (typeof t === "number" && Number.isInteger(t) && !v.msgTypes.includes(t)) {
          v.msgTypes.push(t);
        }
      }
      v.msgTypes.sort((a, b) => a - b);
    }
    if (valid) {
      v.lat = lat;
      v.lon = lon;
      v.sogKn = num(d.sog_kn);
      v.cogDeg = num(d.cog_deg);
      v.headingDeg = num(d.heading_deg);
      v.rotDegMin = num(d.rot_deg_min);
      // Flags of the latest report: a report without them says they are over.
      v.maneuver = bool(d.maneuver);
      v.offPosition = bool(d.off_position);
      v.lastPositionMs = e.tsMs;
      const last = v.track[v.track.length - 1];
      if (last === undefined || last.lat !== lat || last.lon !== lon) {
        v.track.push({ lat, lon, tsMs: e.tsMs, sogKn: v.sogKn });
        if (v.track.length > MAX_TRACK) v.track.shift();
      }
    }
  }
  addMessages(events, byMmsi);
  return [...byMmsi.values()]
    .filter((v) => nowMs - v.lastHeardMs <= DROP_AFTER_MS)
    .sort((a, b) => b.lastHeardMs - a.lastHeardMs);
}

function emptyVessel(mmsi: number, cls: VesselClass, tsMs: number): Vessel {
  return {
    mmsi,
    cls,
    name: null,
    callsign: null,
    imo: null,
    shipType: null,
    typeText: null,
    status: null,
    statusText: null,
    lat: null,
    lon: null,
    sogKn: null,
    cogDeg: null,
    headingDeg: null,
    altitudeM: null,
    destination: null,
    eta: null,
    draughtM: null,
    lengthM: null,
    beamM: null,
    dims: null,
    rotDegMin: null,
    mothershipMmsi: null,
    msgTypes: [],
    messages: null,
    firstHeardMs: tsMs,
    lastPositionMs: null,
    lastHeardMs: tsMs,
    reports: 0,
    track: [],
    accuracyHigh: null,
    raim: null,
    epfd: null,
    aisVersion: null,
    maneuver: null,
    utc: null,
    virtualAton: null,
    offPosition: null,
    signalDb: null,
    weather: [],
    inland: null,
    persons: null,
    safety: [],
  };
}

/** Safety texts seen, newest first (a text is listed once per sender and recipient). */
export function safetyTexts(events: readonly DecoderEvent[]): SafetyText[] {
  const out = new Map<string, SafetyText>();
  for (const e of events) {
    if (e.kind !== AIS_MESSAGE) continue;
    const d = eventData(e);
    const from = num(d.mmsi);
    const text = str(d.text);
    if (d.safety !== true || from === null || text === null) continue;
    const dest = num(d.dest_mmsi);
    const key = `${from}|${dest}|${text}`;
    const known = out.get(key);
    if (known === undefined || known.tsMs < e.tsMs)
      out.set(key, { from, dest, text, tsMs: e.tsMs });
  }
  return [...out.values()].sort((a, b) => b.tsMs - a.tsMs);
}

/** What the binary and safety messages add to the vessels of `byMmsi`. */
function addMessages(events: readonly DecoderEvent[], byMmsi: Map<number, Vessel>): void {
  const sorted = events
    .filter((e) => e.kind === AIS_MESSAGE)
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);
  /** Senders known by their messages only. */
  const messageOnly = new Set<Vessel>();
  for (const e of sorted) {
    const d = eventData(e);
    const mmsi = num(d.mmsi);
    if (mmsi === null) continue;
    let v = byMmsi.get(mmsi);
    const met = rec(d.met);
    const lat = num(met?.lat);
    const lon = num(met?.lon);
    // A weather station that sends nothing else is listed for its reports.
    if (v === undefined && lat !== null && lon !== null) {
      const kind = mmsiKind(mmsi).text;
      v = emptyVessel(mmsi, kind === "Aid to navigation" ? "aton" : "base", e.tsMs);
      v.name = str(d.name);
      byMmsi.set(mmsi, v);
      messageOnly.add(v);
    }
    if (v === undefined) continue;
    v.lastHeardMs = Math.max(v.lastHeardMs, e.tsMs);
    if (met !== null) {
      // A station known only by its weather reports counts those.
      if (v.msgTypes.length === 0) v.reports += 1;
      const site = { lat, lon, data: met, tsMs: e.tsMs };
      v.weather = [site, ...v.weather.filter((w) => w.lat !== lat || w.lon !== lon)].slice(
        0,
        MAX_SITES,
      );
    }
    v.inland = rec(d.inland) ?? v.inland;
    v.persons = num(d.persons) ?? v.persons;
  }
  // One measuring position places such a station; with several, where it stands is unknown and
  // only the sites are drawn.
  for (const v of messageOnly) {
    const [site, ...others] = v.weather;
    if (site !== undefined && others.length === 0) {
      v.lat = site.lat;
      v.lon = site.lon;
      v.lastPositionMs = site.tsMs;
    }
  }
  for (const text of safetyTexts(events)) {
    for (const mmsi of new Set([text.from, text.dest])) {
      const v = mmsi === null ? undefined : byMmsi.get(mmsi);
      if (v !== undefined && v.safety.length < MAX_SAFETY) v.safety.push(text);
    }
  }
}

/** The MMSI of an AIS-SART, man-overboard device or EPIRB beacon. */
const isBeacon = (mmsi: number): boolean => /^97[024]/.test(String(mmsi).padStart(9, "0"));

/**
 * A vessel or beacon in distress: navigational status 14, or a beacon that has not said what it
 * is doing. A beacon under test sends status 15.
 */
export function inDistress(v: Pick<Vessel, "status" | "mmsi">): boolean {
  return v.status === 14 || (v.status === null && isBeacon(v.mmsi));
}

export function isBeaconTest(v: Pick<Vessel, "status" | "mmsi">): boolean {
  return v.status === 15 && isBeacon(v.mmsi);
}

/** Weather sites away from the sender's own position (all of them when it has none). */
export function remoteSites(v: Pick<Vessel, "lat" | "lon" | "weather">): WeatherSite[] {
  return v.weather.filter(
    (w) =>
      w.lat !== null &&
      w.lon !== null &&
      (v.lat === null ||
        v.lon === null ||
        distanceKm({ lat: v.lat, lon: v.lon }, { lat: w.lat, lon: w.lon }) > OWN_SITE_KM),
  );
}

/** The hull's reference point from an event: the four distances, else length and beam amidships. */
function hullOf(d: Record<string, unknown>): HullDims | null {
  const bow = num(d.dim_bow_m);
  const stern = num(d.dim_stern_m);
  const port = num(d.dim_port_m);
  const starboard = num(d.dim_starboard_m);
  if (bow !== null && stern !== null && port !== null && starboard !== null) {
    if (bow + stern > 0 && port + starboard > 0)
      return { bow, stern, port, starboard, exact: true };
  }
  const length = num(d.length_m);
  const beam = num(d.beam_m);
  if (length !== null && beam !== null && length > 0 && beam > 0) {
    return {
      bow: length / 2,
      stern: length / 2,
      port: beam / 2,
      starboard: beam / 2,
      exact: false,
    };
  }
  return null;
}

/** Vessels that have a position to draw. */
export const positioned = (list: readonly Vessel[]): (Vessel & { lat: number; lon: number })[] =>
  list.filter((v): v is Vessel & { lat: number; lon: number } => v.lat !== null && v.lon !== null);

/** What the symbol shows. */
export function groupOf(v: Pick<Vessel, "cls" | "shipType">): VesselGroup {
  if (v.cls === "base") return "base";
  if (v.cls === "aton") return "aton";
  if (v.cls === "sar") return "sar";
  const t = v.shipType;
  if (t === null) return "other";
  if (t === 30) return "fishing";
  if (t === 31 || t === 32 || t === 52) return "tug";
  if (t === 36) return "sailing";
  if (t === 37) return "pleasure";
  if (t === 35 || (t >= 50 && t <= 59)) return "special";
  if (t >= 40 && t <= 49) return "highspeed";
  if (t >= 60 && t <= 69) return "passenger";
  if (t >= 70 && t <= 79) return "cargo";
  if (t >= 80 && t <= 89) return "tanker";
  return "other";
}

/** At or below this speed a vessel is drawn as a dot, not as an arrow. */
export const MOORED_BELOW_KN = 0.5;

/** The direction the symbol points: the heading if the vessel sends one, else the course. */
export function pointing(v: Pick<Vessel, "headingDeg" | "cogDeg" | "sogKn">): number | null {
  if (v.sogKn !== null && v.sogKn < MOORED_BELOW_KN && v.headingDeg === null) return null;
  return v.headingDeg ?? v.cogDeg;
}

/** The name, else the callsign, else the MMSI. */
export function displayName(v: Pick<Vessel, "name" | "callsign" | "mmsi">): string {
  return v.name ?? v.callsign ?? String(v.mmsi);
}

/** "12 m x 4 m" */
export function formatSize(v: Pick<Vessel, "lengthM" | "beamM">): string | null {
  if (v.lengthM === null) return null;
  return v.beamM === null ? `${v.lengthM} m` : `${v.lengthM} m × ${v.beamM} m`;
}

/** 1 for a vessel heard recently, 0.45 once it is stale. */
export function vesselOpacity(v: Pick<Vessel, "lastHeardMs">, nowMs: number): number {
  return nowMs - v.lastHeardMs > STALE_AFTER_MS ? 0.45 : 1;
}

/** "3 min ago", "just now". */
export function heardAgo(v: Pick<Vessel, "lastHeardMs">, nowMs: number): string {
  const secs = Math.max(0, Math.round((nowMs - v.lastHeardMs) / 1000));
  if (secs < 10) return "just now";
  if (secs < 60) return `${secs} s ago`;
  const min = Math.floor(secs / 60);
  if (min < 60) return `${min} min ago`;
  const h = Math.floor(min / 60);
  return h < 24 ? `${h} h ${min % 60} min ago` : `${Math.floor(h / 24)} d ago`;
}

/** Case-insensitive match on name, callsign, MMSI, IMO and destination. */
export function matches(v: Vessel, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (q === "") return true;
  return [v.name, v.callsign, String(v.mmsi), v.imo === null ? null : String(v.imo), v.destination]
    .filter((x): x is string => x !== null)
    .some((x) => x.toLowerCase().includes(q));
}
