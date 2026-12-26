// How decoder events are shown: a pure model per event (badge, headline, tags, detail line, field
// list, optional map link) that the log rows and the detail dialog render. Built-in detectors
// (source `core`) keep their one-line rows in EventLog; this file covers plugin events
// (docs/plugins-decoders.md) and falls back to a generic key/value view for anything unknown, so a
// new plugin shows up readable without a UI change.

import { isRec, type Rec } from "../spectrum/api";
import { FT8_MESSAGE, WSPR_SPOT, gridCentre } from "../ft8/model";
import {
  DRM_MODE,
  DRM_SERVICE,
  DRM_SIGNAL,
  DRM_TEXT,
  formatDb as drmDb,
  modeLabel as drmModeLabel,
  parseService as parseDrmService,
  serviceFacts as drmFacts,
  serviceName as drmName,
} from "../drm/model";
import {
  DSD_CALL_END,
  DSD_CALL_START,
  channelLabel,
  encryptionLabel as dsdEncryptionLabel,
  formatDuration as dsdDuration,
  parseCall as parseDsdCall,
  protocolLabel,
  sourceLabel,
  targetLabel,
} from "../dsd/model";
import {
  TETRA_CALL_END,
  TETRA_CALL_START,
  TETRA_CELL,
  TETRA_NEIGHBOUR,
  TETRA_SDS,
  TETRA_STATUS,
  cellEncryptionLabel,
  cellLabel,
  callFacts as tetraCallFacts,
  channelLabel as tetraChannel,
  formatDuration as tetraDuration,
  parseRoute as tetraRoute,
  routeLabel as tetraRouteLabel,
  networkLabel,
  parseCall as parseTetraCall,
  parseCell,
  parseNeighbour,
  sourceLabel as tetraSource,
  targetLabel as tetraTarget,
} from "../tetra/model";
import { AIS_MESSAGE, AIS_VESSEL, formatSpeed } from "../ais/format";
import { inlandRows, metRows } from "../ais/messageText";
import { ambiguityText, phgText, telemetryRows, weatherRows } from "../digital/aprsText";
import {
  ACARS_MESSAGE,
  VDL2_MESSAGE,
  aircraftRef,
  decodedJson,
  labelText,
  type AircraftRef,
} from "../datalink/model";
import {
  adscFields,
  adscPosition,
  frameFields,
  messageFields,
  radioFields,
  xidFields,
  xidPosition,
} from "../datalink/fields";
import type { BadgeTone } from "../ui";
import {
  M17_CALL_END,
  M17_CALL_START,
  encryptionLabel,
  formatDuration,
  parseCall,
} from "../m17/model";
import { CORE_SOURCE, formatMhz, isCoreKind, type DecoderEvent } from "./events";

export interface EventField {
  label: string;
  value: string;
  mono?: boolean;
}

export interface EventLink {
  href: string;
  label: string;
}

export interface EventView {
  /** Short badge text. */
  label: string;
  tone: BadgeTone;
  /** Tooltip of the badge. */
  title: string;
  /** First line: who or what (callsign, RIC, sensor model). */
  headline: string;
  /** Small facts after the headline (type, baud rate, path). */
  tags: string[];
  /** Second line: the content (message text, position, readings). */
  detail: string | null;
  fields: EventField[];
  link: EventLink | null;
  /** Monospace headline (addresses). */
  mono: boolean;
  /** Pretty printed event data for the detail dialog; null if there is none. */
  raw: string | null;
  /** The aircraft a datalink message is about (to link it to the ADS-B map). */
  aircraft?: AircraftRef | null;
}

/** The plugin's own event data (`meta.data` of a stored event). */
export function eventData(e: DecoderEvent): Rec {
  const d = e.meta.data;
  return isRec(d) ? d : {};
}

const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);

function put(fields: EventField[], label: string, value: string | number | null, mono = false) {
  if (value === null || value === "") return;
  fields.push({ label, value: String(value), mono });
}

/** Scalar members of `data` that are not in `skip`, as "key: value" fields. */
function leftovers(data: Rec, skip: ReadonlySet<string>): EventField[] {
  const out: EventField[] = [];
  for (const [k, v] of Object.entries(data)) {
    if (skip.has(k)) continue;
    if (typeof v === "string" || typeof v === "number" || typeof v === "boolean") {
      out.push({ label: k, value: String(v), mono: true });
    } else if (Array.isArray(v) && v.every((x) => typeof x !== "object")) {
      out.push({ label: k, value: v.join(", "), mono: true });
    }
  }
  return out;
}

function rawJson(data: Rec): string | null {
  return Object.keys(data).length === 0 ? null : JSON.stringify(data, null, 2);
}

// ---------- POCSAG / FLEX ----------

const POCSAG_FUNCTION: Record<number, string> = {
  0: "0 (numeric)",
  1: "1 (tone 1)",
  2: "2 (tone 2)",
  3: "3 (alphanumeric)",
};

function pocsag(e: DecoderEvent, d: Rec): EventView {
  const address = num(d.address);
  const fn = num(d.function);
  const baud = num(d.baud);
  const kind = str(d.kind);
  const message = typeof d.message === "string" ? d.message : e.value;
  const fields: EventField[] = [];
  put(fields, "Address (RIC)", address, true);
  put(fields, "Function", fn === null ? null : (POCSAG_FUNCTION[fn] ?? String(fn)));
  put(fields, "Type", kind);
  put(fields, "Baud", baud);
  put(fields, "Message", message);
  return {
    label: "POCSAG",
    tone: "warn",
    title: "POCSAG pager message",
    headline: address === null ? "continuation" : `RIC ${address}`,
    tags: [
      ...(fn === null ? [] : [`F${fn}`]),
      ...(kind === null ? [] : [kind]),
      ...(baud === null ? [] : [`${baud} baud`]),
    ],
    detail: message === "" ? "(empty)" : message,
    fields,
    link: null,
    mono: true,
    raw: rawJson(d),
  };
}

function flex(e: DecoderEvent, d: Rec): EventView {
  const capcode = num(d.capcode);
  const group = Array.isArray(d.capcodes) ? d.capcodes.filter((x) => typeof x === "number") : [];
  const baud = num(d.baud);
  const kind = str(d.kind);
  const message = typeof d.message === "string" ? d.message : e.value;
  const fields: EventField[] = [];
  put(fields, "Capcode", capcode, true);
  if (group.length > 1) put(fields, "Group capcodes", group.join(", "), true);
  put(fields, "Type", kind);
  put(fields, "Baud", baud);
  put(fields, "Levels", num(d.levels));
  put(fields, "Cycle", num(d.cycle));
  put(fields, "Frame", num(d.frame));
  put(fields, "Phase", str(d.phase));
  put(fields, "Message", message);
  return {
    label: "FLEX",
    tone: "warn",
    title: "FLEX pager message",
    headline:
      capcode === null
        ? "FLEX"
        : `Capcode ${capcode}${group.length > 1 ? ` +${group.length - 1}` : ""}`,
    tags: [...(kind === null ? [] : [kind]), ...(baud === null ? [] : [`${baud} baud`])],
    detail: message === "" ? "(empty)" : message,
    fields,
    link: null,
    mono: true,
    raw: rawJson(d),
  };
}

// ---------- APRS ----------

/** Names of common APRS symbols: primary table `/`, alternate table `\`. */
const APRS_SYMBOLS: Record<string, string> = {
  "/>": "car",
  "/<": "motorcycle",
  "/-": "house",
  "/#": "digipeater",
  "/_": "weather station",
  "/k": "truck",
  "/u": "truck (18-wheeler)",
  "/v": "van",
  "/j": "jeep",
  "/b": "bicycle",
  "/[": "runner",
  "/O": "balloon",
  "/'": "small aircraft",
  "/^": "large aircraft",
  "/X": "helicopter",
  "/Y": "yacht",
  "/s": "ship",
  "/a": "ambulance",
  "/f": "fire truck",
  "/U": "bus",
  "/R": "recreational vehicle",
  "/r": "antenna",
  "/y": "yagi antenna",
  "/$": "phone",
  "/&": "gateway",
  "/I": "TCP/IP station",
  "/p": "rover",
  "/.": "x",
  "/!": "police",
  "/;": "campground",
  "/%": "DX cluster",
  "\\#": "digipeater (overlay)",
  "\\&": "gateway (overlay)",
  "\\>": "car (overlay)",
  "\\_": "weather station (overlay)",
  "\\-": "house (overlay)",
  "\\n": "node",
};

export function aprsSymbolName(symbol: string): string | null {
  return APRS_SYMBOLS[symbol] ?? null;
}

/** "52.50833, 13.40500" or null if the pair is not a valid position. */
export function formatCoords(lat: number, lon: number): string | null {
  if (lat < -90 || lat > 90 || lon < -180 || lon > 180) return null;
  return `${lat.toFixed(5)}, ${lon.toFixed(5)}`;
}

/** OpenStreetMap link of a position; opens only when the user clicks it. */
export function mapLink(lat: number, lon: number): EventLink | null {
  if (formatCoords(lat, lon) === null) return null;
  const la = lat.toFixed(5);
  const lo = lon.toFixed(5);
  return {
    href: `https://www.openstreetmap.org/?mlat=${la}&mlon=${lo}#map=14/${la}/${lo}`,
    label: "Open map",
  };
}

function aprs(e: DecoderEvent, d: Rec): EventView {
  const from = str(d.source) ?? "?";
  const type = str(d.type) ?? "packet";
  const path = Array.isArray(d.path)
    ? d.path.filter((x): x is string => typeof x === "string")
    : [];
  const lat = num(d.lat);
  const lon = num(d.lon);
  const coords = lat !== null && lon !== null ? formatCoords(lat, lon) : null;
  const comment = str(d.comment);
  const symbol = str(d.symbol);
  const symbolName = symbol === null ? null : aprsSymbolName(symbol);
  const name = str(d.name);

  let detail: string | null;
  if (type === "message") {
    const text = str(d.message) ?? "";
    detail = `to ${str(d.addressee) ?? "?"}: ${text}`;
  } else if (type === "status") {
    detail = str(d.status);
  } else if (coords !== null) {
    detail = comment === null ? coords : `${coords} · ${comment}`;
  } else {
    detail = str(d.info) ?? (e.value === "" ? null : e.value);
  }

  const fields: EventField[] = [];
  put(fields, "From", from, true);
  put(fields, "To", str(d.dest), true);
  put(fields, "Via", path.length === 0 ? null : path.join(", "), true);
  put(fields, "Type", type);
  put(fields, "Name", name);
  if (coords !== null) put(fields, "Position", coords, true);
  if (symbol !== null)
    put(fields, "Symbol", symbolName === null ? symbol : `${symbol} · ${symbolName}`, true);
  put(fields, "Comment", comment);
  const course = num(d.course);
  const speed = num(d.speed_kn);
  const alt = num(d.altitude_m);
  put(fields, "Course", course === null ? null : `${course}°`);
  put(fields, "Speed", speed === null ? null : `${speed} kn`);
  put(fields, "Altitude", alt === null ? null : `${alt} m`);
  put(fields, "Addressee", str(d.addressee), true);
  put(fields, "Message", str(d.message));
  put(fields, "Message id", str(d.message_id), true);
  put(fields, "Status", str(d.status));
  put(fields, "Mic-E", str(d.mice_status));
  put(fields, "Device", str(d.device));
  put(fields, "Locator", str(d.grid), true);
  put(fields, "Precision", ambiguityText(d.ambiguity));
  put(fields, "Station", phgText(d.phg));
  put(fields, "Range", num(d.range_km) === null ? null : `${num(d.range_km)} km`);
  put(fields, "Station time", str(d.report_time));
  put(fields, "Message kind", str(d.message_kind));
  const weather = weatherRows(d.weather);
  const telemetry = telemetryRows(d.telemetry);
  for (const [label, value] of [...weather, ...telemetry]) put(fields, label, value);
  put(fields, "Raw", str(d.info), true);
  const emergency = d.emergency === true;
  if (weather.length > 0 && type === "weather")
    detail = weather.map(([k, v]) => `${k} ${v}`).join(", ");
  if (telemetry.length > 0 && type === "telemetry")
    detail = telemetry.map(([k, v]) => `${k} ${v}`).join(", ");

  return {
    label: "APRS",
    tone: emergency ? "danger" : "success",
    title: "APRS packet",
    headline: name !== null ? `${name} (${from})` : from,
    tags: [
      ...(emergency ? ["EMERGENCY"] : []),
      type,
      ...(path.length > 0 ? [`via ${path.join(",")}`] : []),
    ],
    detail,
    fields,
    link: lat !== null && lon !== null ? mapLink(lat, lon) : null,
    mono: true,
    raw: rawJson(d),
  };
}

// ---------- FT8 / FT4 / WSPR ----------

const signed = (v: number): string => (v > 0 ? `+${v}` : String(v));

/** SNR, time offset and audio frequency, the facts every weak-signal decode carries. */
function weakSignalTags(d: Rec): string[] {
  const snr = num(d.snr);
  const dt = num(d.dt);
  const freq = num(d.freq_hz);
  const rf = num(d.rf_hz);
  const tags: string[] = [];
  if (snr !== null) tags.push(`${signed(snr)} dB`);
  if (dt !== null) tags.push(`dt ${signed(Math.round(dt * 10) / 10)} s`);
  if (rf !== null) tags.push(`${formatMhz(rf)} MHz`);
  else if (freq !== null) tags.push(`${freq} Hz`);
  return tags;
}

function gridLink(grid: string | null): EventLink | null {
  const centre = grid === null ? null : gridCentre(grid);
  if (centre === null) return null;
  const link = mapLink(centre[0], centre[1]);
  return link === null
    ? null
    : { href: link.href.replace("#map=14/", "#map=8/"), label: "Open locator on map" };
}

function weakSignalFields(d: Rec): EventField[] {
  const fields: EventField[] = [];
  put(fields, "Slot (UTC)", str(d.time), true);
  put(fields, "Callsign", str(d.callsign), true);
  put(fields, "To", str(d.to), true);
  put(fields, "Locator", str(d.grid), true);
  const snr = num(d.snr);
  put(fields, "SNR", snr === null ? null : `${signed(snr)} dB`);
  const dt = num(d.dt);
  put(fields, "Time offset", dt === null ? null : `${signed(dt)} s`);
  const freq = num(d.freq_hz);
  put(fields, "Audio frequency", freq === null ? null : `${freq} Hz`);
  const rf = num(d.rf_hz);
  put(fields, "Frequency", rf === null ? null : `${formatMhz(rf)} MHz`, true);
  return fields;
}

function ft8(e: DecoderEvent, d: Rec): EventView {
  const mode = str(d.mode) === "ft4" ? "FT4" : "FT8";
  const message = str(d.message) ?? e.value;
  const callsign = str(d.callsign);
  const to = str(d.to);
  const grid = str(d.grid);
  const fields = weakSignalFields(d);
  put(fields, "Message", message);
  return {
    label: mode,
    tone: d.cq === true ? "success" : "accent",
    title: `${mode} message`,
    headline: callsign ?? (message === "" ? mode : message.split(" ")[0] || mode),
    tags: weakSignalTags(d),
    detail: to !== null && callsign !== null ? `${to} ← ${message}` : message,
    fields,
    link: gridLink(grid),
    mono: true,
    raw: rawJson(d),
  };
}

function wspr(e: DecoderEvent, d: Rec): EventView {
  const callsign = str(d.callsign);
  const grid = str(d.grid);
  const dbm = num(d.power_dbm);
  const drift = num(d.drift);
  const fields = weakSignalFields(d);
  put(fields, "Power", dbm === null ? null : `${dbm} dBm`);
  put(fields, "Drift", drift === null ? null : `${signed(drift)} Hz/min`);
  const detail = [
    grid,
    dbm === null ? null : `${dbm} dBm`,
    drift === null ? null : `drift ${signed(drift)} Hz/min`,
  ]
    .filter((x): x is string => x !== null)
    .join(" · ");
  return {
    label: "WSPR",
    tone: "neutral",
    title: "WSPR spot",
    headline: callsign ?? "unknown beacon",
    tags: weakSignalTags(d),
    detail: detail === "" ? e.value || null : detail,
    fields,
    link: gridLink(grid),
    mono: true,
    raw: rawJson(d),
  };
}

// ---------- rtl_433 ----------

type Reading = readonly [key: string, label: string, format: (v: number) => string];

export const READINGS: readonly Reading[] = [
  ["temperature_C", "Temperature", (v) => `${round(v)} °C`],
  ["temperature_F", "Temperature", (v) => `${round(v)} °F`],
  ["humidity", "Humidity", (v) => `${round(v)} %`],
  ["pressure_hPa", "Pressure", (v) => `${round(v)} hPa`],
  ["pressure_kPa", "Pressure", (v) => `${round(v)} kPa`],
  ["pressure_PSI", "Pressure", (v) => `${round(v)} psi`],
  ["wind_avg_km_h", "Wind", (v) => `${round(v)} km/h`],
  ["wind_max_km_h", "Gust", (v) => `${round(v)} km/h`],
  ["wind_dir_deg", "Wind direction", (v) => `${round(v)}°`],
  ["rain_mm", "Rain", (v) => `${round(v)} mm`],
  ["moisture", "Moisture", (v) => `${round(v)} %`],
  ["light_lux", "Light", (v) => `${round(v)} lx`],
  ["uv", "UV", (v) => String(round(v))],
  ["battery_V", "Battery", (v) => `${round(v)} V`],
];

/** How a transmission was received (rtl_433 `-M level`, `-M protocol`). */
export const RECEPTION: readonly (readonly [
  key: string,
  label: string,
  format: (v: number | string) => string,
])[] = [
  ["rssi", "RSSI", (v) => `${v} dB`],
  ["snr", "SNR", (v) => `${v} dB`],
  ["noise", "Noise", (v) => `${v} dB`],
  ["freq", "Frequency", (v) => `${v} MHz`],
  ["freq1", "Frequency 1", (v) => `${v} MHz`],
  ["freq2", "Frequency 2", (v) => `${v} MHz`],
  ["mod", "Modulation", String],
  ["protocol", "rtl_433 protocol", String],
];

/** Below this fraction of a full battery the sensor is flagged. */
const BATTERY_LOW = 0.25;

/** rtl_433's `battery_ok`: 0 or 1, or for some models the charge as a fraction in between. */
export function batteryState(v: unknown): { low: boolean; text: string } | null {
  if (typeof v !== "number" && typeof v !== "boolean") return null;
  const level = Number(v);
  if (!Number.isFinite(level)) return null;
  const low = level < BATTERY_LOW;
  const percent = level > 0 && level < 1 ? ` ${Math.round(level * 100)} %` : "";
  return { low, text: `${low ? "low" : "ok"}${percent}` };
}

function round(v: number): number {
  return Math.round(v * 100) / 100;
}

function rtl433(e: DecoderEvent, d: Rec): EventView {
  const model = str(d.model) ?? "unknown sensor";
  const id = d.id;
  const idText = typeof id === "number" || typeof id === "string" ? String(id) : null;
  const channel = d.channel;
  const channelText =
    typeof channel === "number" || typeof channel === "string" ? String(channel) : null;
  const battery = d.battery_ok;

  const fields: EventField[] = [];
  put(fields, "Model", model);
  put(fields, "ID", idText, true);
  put(fields, "Channel", channelText);
  const parts: string[] = [];
  const used = new Set([
    "model",
    "id",
    "channel",
    "summary",
    "battery_ok",
    ...RECEPTION.map(([key]) => key),
  ]);
  for (const [key, label, format] of READINGS) {
    const v = num(d[key]);
    used.add(key);
    if (v === null) continue;
    parts.push(format(v));
    put(fields, label, format(v));
  }
  const power = batteryState(battery);
  if (power !== null) {
    parts.push(`battery ${power.text}`);
    put(fields, "Battery", power.text);
  }
  for (const [key, label, format] of RECEPTION) {
    const v = d[key];
    if (typeof v === "number" || typeof v === "string") put(fields, label, format(v));
  }
  fields.push(...leftovers(d, used));

  return {
    label: "ISM",
    tone: "neutral",
    title: "ISM-band sensor reading (rtl_433)",
    headline: idText === null ? model : `${model} #${idText}`,
    tags: channelText === null ? [] : [`ch ${channelText}`],
    detail: parts.length > 0 ? parts.join(" · ") : e.value || null,
    fields,
    link: null,
    mono: false,
    raw: rawJson(d),
  };
}

// ---------- M17 ----------

function m17(e: DecoderEvent, d: Rec): EventView | null {
  const call = parseCall(d);
  if (call === null) return null;
  const ended = e.kind === M17_CALL_END;
  const crypto = encryptionLabel(call);
  const coords = call.position === null ? null : formatCoords(call.position.lat, call.position.lon);

  const detailParts: string[] = [];
  if (ended && call.durationMs !== null) detailParts.push(formatDuration(call.durationMs));
  if (ended && call.muted) detailParts.push("audio withheld");
  else if (ended && call.audioMs !== null && call.audioMs < (call.durationMs ?? 0) / 2) {
    detailParts.push(`${formatDuration(call.audioMs)} of voice decoded`);
  }
  if (call.text !== null) detailParts.push(`“${call.text}”`);
  if (coords !== null) detailParts.push(coords);

  const fields: EventField[] = [];
  put(fields, "From", call.src, true);
  put(fields, "To", call.dst, true);
  put(fields, "CAN", call.can);
  put(fields, "Content", call.mode);
  put(fields, "Encryption", crypto);
  put(fields, "Text", call.text);
  if (call.position !== null) {
    put(fields, "Position", coords, true);
    put(
      fields,
      "Altitude",
      call.position.altitudeM === null ? null : `${call.position.altitudeM} m`,
    );
    put(fields, "Speed", call.position.speedKmh === null ? null : `${call.position.speedKmh} km/h`);
    put(
      fields,
      "Bearing",
      call.position.bearingDeg === null ? null : `${call.position.bearingDeg}°`,
    );
    put(fields, "Accuracy", call.position.radiusM === null ? null : `${call.position.radiusM} m`);
    put(fields, "Station", call.position.station);
  }
  if (ended) {
    put(fields, "Duration", call.durationMs === null ? null : formatDuration(call.durationMs));
    put(fields, "Voice decoded", call.audioMs === null ? null : formatDuration(call.audioMs));
    put(fields, "Ended", call.reason);
  }

  return {
    label: "M17",
    tone: call.encrypted === true ? "warn" : ended ? "success" : "accent",
    title: ended ? "M17 call ended" : "M17 call started",
    headline: `${call.src} → ${call.dst}`,
    tags: [`CAN ${call.can}`, ...(call.encrypted === true && crypto !== null ? [crypto] : [])],
    detail: detailParts.length > 0 ? detailParts.join(" · ") : ended ? null : "on the air",
    fields,
    link: call.position === null ? null : mapLink(call.position.lat, call.position.lon),
    mono: true,
    raw: rawJson(d),
  };
}

// ---------- DMR / dPMR / NXDN ----------

function dsd(e: DecoderEvent, d: Rec): EventView | null {
  const call = parseDsdCall(d);
  if (call === null) return null;
  const ended = e.kind === DSD_CALL_END;
  const label = protocolLabel(call.mode);
  const channel = channelLabel(call);

  const detailParts: string[] = [];
  if (ended && call.durationMs !== null) detailParts.push(dsdDuration(call.durationMs));
  if (ended && call.muted) detailParts.push("audio withheld");
  else if (ended && call.audioMs !== null && call.audioMs < (call.durationMs ?? 0) / 2) {
    detailParts.push(`${dsdDuration(call.audioMs)} of voice decoded`);
  }

  const fields: EventField[] = [];
  put(fields, "Protocol", label);
  put(fields, "Source ID", call.src, true);
  put(fields, "Target", targetLabel(call), true);
  put(fields, "Call type", call.group === null ? null : call.group ? "group" : "private");
  put(fields, "Slot", call.slot);
  put(fields, "Colour code", call.cc);
  put(fields, "RAN", call.ran);
  put(fields, "Encryption", dsdEncryptionLabel(call));
  if (ended) {
    put(fields, "Duration", call.durationMs === null ? null : dsdDuration(call.durationMs));
    put(fields, "Voice decoded", call.audioMs === null ? null : dsdDuration(call.audioMs));
    put(fields, "Ended", call.reason);
  }

  return {
    label,
    tone: call.encrypted ? "warn" : ended ? "success" : "accent",
    title: ended ? `${label} call ended` : `${label} call started`,
    headline: `${sourceLabel(call)} → ${targetLabel(call)}`,
    tags: [
      ...(channel === "" ? [] : [channel]),
      ...(call.encrypted ? [dsdEncryptionLabel(call)] : []),
    ],
    detail: detailParts.length > 0 ? detailParts.join(" · ") : ended ? null : "on the air",
    fields,
    link: null,
    mono: true,
    raw: rawJson(d),
  };
}

// ---------- DRM ----------

function numberOf(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

function drm(e: DecoderEvent, d: Rec): EventView | null {
  const base = { link: null, mono: false, raw: rawJson(d) };
  switch (e.kind) {
    case DRM_SIGNAL: {
      const locked = d.locked === true;
      const fields: EventField[] = [];
      const snr = numberOf(d.snr_db);
      const mer = numberOf(d.mer_db);
      put(fields, "SNR", snr === null ? null : drmDb(snr));
      put(fields, "MER", mer === null ? null : drmDb(mer));
      put(fields, "Mode", typeof d.mode === "string" ? d.mode : null);
      const width = numberOf(d.bandwidth_khz);
      put(fields, "Bandwidth", width === null ? null : `${width} kHz`);
      return {
        label: "DRM",
        tone: locked ? "success" : "neutral",
        title: locked ? "DRM signal locked" : "DRM signal lost",
        headline: locked ? "Signal locked" : "Signal lost",
        tags: width === null ? [] : [`${width} kHz`],
        detail: null,
        fields,
        ...base,
      };
    }
    case DRM_MODE: {
      const width = numberOf(d.bandwidth_khz);
      const mode = {
        robustness: typeof d.robustness === "string" ? d.robustness : "?",
        bandwidthKhz: width,
        interleaver: typeof d.interleaver === "string" ? d.interleaver : "?",
        sdcMode: typeof d.sdc_mode === "string" ? d.sdc_mode : "?",
        mscMode: typeof d.msc_mode === "string" ? d.msc_mode : "?",
        protectionA: numberOf(d.protection_a) ?? 0,
        protectionB: numberOf(d.protection_b) ?? 0,
        audioServices: numberOf(d.audio_services) ?? 0,
        dataServices: numberOf(d.data_services) ?? 0,
      };
      const fields: EventField[] = [];
      put(fields, "Robustness mode", mode.robustness);
      put(fields, "Bandwidth", width === null ? null : `${width} kHz`);
      put(fields, "MSC modulation", mode.mscMode);
      put(fields, "SDC modulation", mode.sdcMode);
      put(fields, "Interleaver", mode.interleaver);
      put(fields, "Protection (A / B)", `${mode.protectionA} / ${mode.protectionB}`);
      put(fields, "Audio services", mode.audioServices);
      put(fields, "Data services", mode.dataServices);
      return {
        label: "Mode",
        tone: "neutral",
        title: "DRM transmission mode",
        headline: drmModeLabel(mode),
        tags: [],
        detail: `${mode.sdcMode} SDC · ${mode.interleaver} interleaver`,
        fields,
        ...base,
      };
    }
    case DRM_SERVICE: {
      const service = parseDrmService(d);
      if (service === null) return null;
      const fields: EventField[] = [];
      put(fields, "Label", service.label);
      put(fields, "Service ID", service.id, true);
      put(fields, "Type", service.audio ? "audio" : "data");
      put(fields, "Coding", service.codec);
      put(
        fields,
        "Bit rate",
        service.bitrateKbps === null ? null : `${service.bitrateKbps} kbit/s`,
      );
      put(fields, "Playable", service.playable ? "yes" : "no (needs a Dream with fdk-aac)");
      return {
        label: "Station",
        tone: service.playable ? "accent" : "warn",
        title: "DRM service",
        headline: drmName(service),
        tags: [],
        detail: drmFacts(service),
        fields,
        ...base,
      };
    }
    case DRM_TEXT: {
      const text = typeof d.text === "string" ? d.text : null;
      if (text === null) return null;
      const label = typeof d.label === "string" ? d.label : "";
      const fields: EventField[] = [];
      put(fields, "Text", text);
      put(fields, "Station", label);
      put(fields, "Service ID", typeof d.service === "string" ? d.service : null, true);
      return {
        label: "Text",
        tone: "neutral",
        title: "DRM text message",
        headline: label !== "" ? label : "Text message",
        tags: [],
        detail: text,
        fields,
        ...base,
      };
    }
    default:
      return null;
  }
}

// ---------- TETRA ----------

function tetraCall(e: DecoderEvent, d: Rec): EventView | null {
  const call = parseTetraCall(d);
  if (call === null) return null;
  const ended = e.kind === TETRA_CALL_END;
  const channel = tetraChannel(call);
  const detailParts: string[] = [];
  if (ended && call.durationMs !== null) detailParts.push(tetraDuration(call.durationMs));
  if (ended && call.muted) detailParts.push("audio withheld");
  else if (ended && call.voiceMs !== null && call.audioMs === 0 && call.voiceMs > 0) {
    detailParts.push("voice not decoded (no ETSI codec?)");
  }
  const fields: EventField[] = [];
  put(fields, "Calling party (SSI)", call.src, true);
  put(fields, "Called party / group (SSI)", call.dst, true);
  put(fields, "Last talker (SSI)", call.talker, true);
  put(fields, "Direct mode", call.dmo === null ? null : tetraRouteLabel(call.dmo));
  put(fields, "Traffic channel", call.usage);
  put(fields, "Call identifier", call.cid);
  put(fields, "Encryption", call.encrypted ? "encrypted" : "clear");
  for (const [label, value] of tetraCallFacts(call)) put(fields, label, value);
  if (ended) {
    put(fields, "Duration", call.durationMs === null ? null : tetraDuration(call.durationMs));
    put(fields, "Voice on air", call.voiceMs === null ? null : tetraDuration(call.voiceMs));
    put(fields, "Voice decoded", call.audioMs === null ? null : tetraDuration(call.audioMs));
    put(fields, "Ended", call.reason);
    put(fields, "Network notice", call.detail);
  }
  return {
    label: "TETRA",
    tone: call.encrypted ? "warn" : ended ? "success" : "accent",
    title: ended ? "TETRA call ended" : "TETRA call started",
    headline: `${tetraSource(call)} → ${tetraTarget(call)}`,
    tags: [
      ...(call.dmo === null ? [] : [tetraRouteLabel(call.dmo)]),
      ...(channel === "" ? [] : [channel]),
      ...(call.encrypted ? ["encrypted"] : []),
    ],
    detail: detailParts.length > 0 ? detailParts.join(" · ") : ended ? null : "on the air",
    fields,
    link: null,
    mono: true,
    raw: rawJson(d),
  };
}

function tetra(e: DecoderEvent, d: Rec): EventView | null {
  switch (e.kind) {
    case TETRA_CALL_START:
    case TETRA_CALL_END:
      return tetraCall(e, d);
    case TETRA_SDS: {
      const text = str(d.text);
      const fields: EventField[] = [];
      put(fields, "From (SSI)", num(d.src), true);
      put(fields, "To (SSI)", num(d.dst), true);
      put(fields, "Protocol", str(d.protocol), true);
      put(fields, "Text", text);
      const lat = num(d.lat);
      const lon = num(d.lon);
      const position = lat === null || lon === null ? null : `${lat.toFixed(6)}, ${lon.toFixed(6)}`;
      put(fields, "Position", position, true);
      put(fields, "Speed (km/h)", num(d.speed_kmh));
      put(fields, "Decoder description", str(d.info), true);
      const route = tetraRoute(d);
      put(fields, "Direct mode", route === null ? null : tetraRouteLabel(route));
      return {
        label: "TETRA SDS",
        tone: "accent",
        title: "TETRA short data message",
        headline: `${num(d.src) ?? "?"} → ${num(d.dst) ?? "—"}`,
        tags: str(d.protocol) === null ? [] : [String(d.protocol)],
        detail: text ?? position,
        fields,
        link: null,
        mono: true,
        raw: rawJson(d),
      };
    }
    case TETRA_STATUS: {
      const fields: EventField[] = [];
      put(fields, "From (SSI)", num(d.src), true);
      put(fields, "To (SSI)", num(d.dst), true);
      put(fields, "Status value", num(d.status), true);
      const route = tetraRoute(d);
      put(fields, "Direct mode", route === null ? null : tetraRouteLabel(route));
      return {
        label: "TETRA status",
        tone: "neutral",
        title: "TETRA status message",
        headline: `${num(d.src) ?? "?"} → ${num(d.dst) ?? "—"}`,
        tags: [],
        detail: `status ${num(d.status) ?? "?"}`,
        fields,
        link: null,
        mono: true,
        raw: rawJson(d),
      };
    }
    case TETRA_CELL: {
      const cell = parseCell(d);
      if (cell === null) return null;
      const encryption = cellEncryptionLabel(cell);
      const fields: EventField[] = [];
      put(fields, "MCC / MNC", networkLabel(cell), true);
      put(fields, "Colour code", cell.cc);
      put(fields, "Location area", cell.la);
      put(fields, "Services", cell.services.join(", "));
      put(fields, "Uplink (MHz)", cell.ulHz === null ? null : formatMhz(cell.ulHz), true);
      put(fields, "Encryption modes seen", cell.encryptionModes.join(", "));
      put(fields, "CCK identifier", cell.cckId);
      return {
        label: "TETRA cell",
        tone: cell.encryption === "air-interface" ? "warn" : "neutral",
        title: "TETRA cell information",
        headline: cellLabel(cell),
        tags: encryption === null ? [] : [encryption],
        detail: cell.services.length > 0 ? cell.services.join(" · ") : null,
        fields,
        link: null,
        mono: true,
        raw: rawJson(d),
      };
    }
    case TETRA_NEIGHBOUR: {
      const n = parseNeighbour(d);
      if (n === null) return null;
      const fields: EventField[] = [];
      put(fields, "Downlink (MHz)", formatMhz(n.dlHz), true);
      put(fields, "MCC / MNC", n.mcc === null || n.mnc === null ? null : `${n.mcc}/${n.mnc}`, true);
      put(fields, "Location area", n.la);
      put(fields, "Uplink (MHz)", n.ulHz === null ? null : formatMhz(n.ulHz), true);
      put(fields, "Cell number", n.cellId);
      return {
        label: "TETRA neighbour",
        tone: "neutral",
        title: "TETRA neighbour cell",
        headline: `${formatMhz(n.dlHz)} MHz`,
        tags: n.la === null ? [] : [`LA ${n.la}`],
        detail: null,
        fields,
        link: null,
        mono: true,
        raw: rawJson(d),
      };
    }
    default:
      return null;
  }
}

// ---------- AIS ----------

/** Binary and safety related messages (AIS types 6, 8, 12, 14). */
function aisMessage(e: DecoderEvent, d: Rec): EventView {
  const mmsi = num(d.mmsi);
  const name = str(d.name);
  const safety = d.safety === true;
  const text = str(d.text);
  const app = str(d.app);
  const dest = num(d.dest_mmsi);
  const rows = [...metRows(d.met), ...inlandRows(d.inland)];
  if (num(d.persons) !== null) rows.push(["Persons on board", String(num(d.persons))]);
  const unknown = safety || app !== null ? null : `DAC ${num(d.dac)} FI ${num(d.fid)}`;
  const fields: EventField[] = [];
  put(fields, "MMSI", mmsi, true);
  put(fields, "Name", name);
  put(fields, "Message type", num(d.msg_type));
  put(fields, "To (MMSI)", dest, true);
  put(fields, "Text", text);
  put(fields, "Content", app);
  put(fields, "Application", unknown, true);
  put(fields, "Data (hex)", str(d.data), true);
  for (const [label, value] of rows) put(fields, label, value);
  put(fields, "Signal", num(d.signal_db) === null ? null : `${num(d.signal_db)} dB`);
  return {
    label: safety ? "AIS safety" : "AIS data",
    tone: safety ? "danger" : "accent",
    title: safety ? "AIS safety related message" : "AIS binary message",
    headline: name ?? (mmsi === null ? e.value : String(mmsi)),
    tags: [
      ...(mmsi !== null && name !== null ? [String(mmsi)] : []),
      ...(dest === null ? [] : [`to ${dest}`]),
    ],
    detail:
      text ??
      (rows.length > 0
        ? rows.map(([k, v]) => `${k} ${v}`).join(", ")
        : `${unknown ?? app}: ${str(d.data) ?? ""}`),
    fields,
    link: null,
    mono: false,
    raw: rawJson(d),
  };
}

function ais(e: DecoderEvent, d: Rec): EventView {
  const mmsi = num(d.mmsi);
  const name = str(d.name);
  const cls = str(d.class);
  const typeText = str(d.ship_type_text) ?? str(d.aton_type_text);
  const speed = formatSpeed(num(d.sog_kn));
  const cog = num(d.cog_deg);
  const destination = str(d.destination);
  const lat = num(d.lat);
  const lon = num(d.lon);
  const fields: EventField[] = [];
  put(fields, "MMSI", mmsi, true);
  put(fields, "Name", name);
  put(fields, "Callsign", str(d.callsign), true);
  put(fields, "IMO", num(d.imo), true);
  put(fields, "Type", typeText);
  put(fields, "Status", str(d.status_text));
  put(fields, "Speed", speed);
  put(fields, "Course", cog === null ? null : `${Math.round(cog)}°`);
  put(fields, "Heading", num(d.heading_deg) === null ? null : `${num(d.heading_deg)}°`);
  put(fields, "Destination", destination);
  put(fields, "ETA (UTC)", str(d.eta), true);
  put(fields, "Draught", num(d.draught_m) === null ? null : `${num(d.draught_m)} m`);
  const length = num(d.length_m);
  const beam = num(d.beam_m);
  put(fields, "Size", length === null ? null : `${length} m${beam === null ? "" : ` × ${beam} m`}`);
  put(fields, "Position", lat !== null && lon !== null ? formatCoords(lat, lon) : null, true);
  put(fields, "Position device", str(d.epfd));
  put(fields, "Signal", num(d.signal_db) === null ? null : `${num(d.signal_db)} dB`);
  return {
    label: cls === "aton" ? "AtoN" : cls === "base" ? "AIS base" : "AIS",
    tone: "accent",
    title: "AIS station report",
    headline: name ?? (mmsi === null ? e.value : String(mmsi)),
    tags: [
      ...(mmsi !== null && name !== null ? [String(mmsi)] : []),
      ...(typeText ? [typeText] : []),
    ],
    detail:
      [speed, cog === null ? null : `${Math.round(cog)}°`, destination && `→ ${destination}`]
        .filter((x): x is string => typeof x === "string" && x !== "")
        .join(" ") || null,
    fields,
    link: lat !== null && lon !== null ? mapLink(lat, lon) : null,
    mono: false,
    raw: rawJson(d),
  };
}

// ---------- ACARS / VDL2 ----------

const mhz = (v: unknown): string | null => {
  const n = num(v);
  return n === null ? null : `${n.toFixed(3)} MHz`;
};

/** ACARS text keeps its line breaks in the detail dialog; the row shows it on one line. */
const oneLine = (text: string): string => text.split(/\s+/).filter(Boolean).join(" ");

function acars(d: Rec): EventView {
  const tail = str(d.tail);
  const flight = str(d.flight);
  const label = str(d.label);
  const text = str(d.text);
  const direction = str(d.direction);
  const meaning = labelText(label);
  const fields: EventField[] = [];
  put(fields, "Registration", tail, true);
  put(fields, "Flight", flight, true);
  put(
    fields,
    "Direction",
    direction === "downlink"
      ? "aircraft to ground"
      : direction === "uplink"
        ? "ground to aircraft"
        : null,
  );
  put(fields, "Label", label === null ? null : meaning === null ? label : `${label} (${meaning})`);
  put(fields, "Frequency", mhz(d.freq_mhz));
  put(fields, "Level", num(d.level) === null ? null : `${num(d.level)} dB`);
  put(fields, "Message no.", str(d.msgno), true);
  fields.push(...messageFields(d), ...radioFields(d), ...adscFields(d));
  const position = adscPosition(d);
  put(fields, "Text", text);
  const decoded = decodedJson(d);
  put(fields, "Decoded content", decoded, true);
  return {
    label: "ACARS",
    tone: "warn",
    title: "ACARS aircraft datalink message",
    headline: tail ?? flight ?? "unknown aircraft",
    tags: [
      ...(tail !== null && flight !== null ? [flight] : []),
      ...(label ? [label] : []),
      ...(direction === "uplink" ? ["uplink"] : []),
    ],
    detail: text === null ? (meaning ?? null) : oneLine(text),
    fields,
    link: position === null ? null : mapLink(position.lat, position.lon),
    mono: true,
    raw: rawJson(d),
    aircraft: aircraftRef(d),
  };
}

const VDL2_KIND: Record<string, string> = {
  acars: "ACARS",
  x25: "X.25 data",
  xid: "link management",
  frame: "frame",
};

function vdl2(d: Rec): EventView {
  const kind = str(d.kind) ?? "frame";
  const icao = str(d.icao);
  const tail = str(d.tail);
  const flight = str(d.flight);
  const label = str(d.label);
  const text = str(d.text);
  const fields: EventField[] = [];
  put(fields, "Registration", tail, true);
  put(fields, "Flight", flight, true);
  put(fields, "ICAO address", icao === null ? null : icao.toUpperCase(), true);
  put(fields, "Content", VDL2_KIND[kind] ?? kind);
  put(
    fields,
    "From",
    str(d.src_addr) ? `${str(d.src_addr)?.toUpperCase()} (${str(d.src_type) ?? "?"})` : null,
    true,
  );
  put(
    fields,
    "To",
    str(d.dst_addr) ? `${str(d.dst_addr)?.toUpperCase()} (${str(d.dst_type) ?? "?"})` : null,
    true,
  );
  put(
    fields,
    "Label",
    label === null ? null : labelText(label) === null ? label : `${label} (${labelText(label)})`,
  );
  put(fields, "Frequency", mhz(d.freq_mhz));
  put(fields, "Level", num(d.level) === null ? null : `${num(d.level)} dB`);
  put(fields, "Message no.", str(d.msgno), true);
  fields.push(
    ...frameFields(d),
    ...messageFields(d),
    ...radioFields(d),
    ...xidFields(d),
    ...adscFields(d),
  );
  const position = adscPosition(d) ?? xidPosition(d);
  put(fields, "Text", text);
  put(fields, "Decoded content", decodedJson(d), true);
  return {
    label: "VDL2",
    tone: "warn",
    title: "VDL Mode 2 aircraft datalink message",
    headline: tail ?? (icao === null ? (flight ?? "unknown aircraft") : icao.toUpperCase()),
    tags: [
      ...(flight !== null && tail !== null ? [flight] : []),
      ...(label ? [label] : [VDL2_KIND[kind] ?? kind]),
    ],
    detail: text === null ? (kind === "acars" ? null : (str(d.summary) ?? null)) : oneLine(text),
    fields,
    link: position === null ? null : mapLink(position.lat, position.lon),
    mono: true,
    raw: rawJson(d),
    aircraft: aircraftRef(d),
  };
}

// ---------- generic ----------

/** "bytes=1920 seq=47": the scalar members of the data, for a one-line summary. */
function compactFields(d: Rec): string {
  return leftovers(d, new Set(["summary"]))
    .map((f) => `${f.label}=${f.value}`)
    .join(" ");
}

function generic(e: DecoderEvent, d: Rec): EventView {
  const fields: EventField[] = [];
  put(fields, "Source", e.source, true);
  put(fields, "Type", e.kind, true);
  fields.push(...leftovers(d, new Set(["summary"])));
  return {
    label: e.kind.length > 14 ? e.kind.slice(0, 13) + "…" : e.kind,
    tone: "neutral",
    title: `${e.kind} from ${e.source}`,
    // The stored value is the plugin's summary or, without one, the raw JSON of the data.
    headline:
      e.value !== "" && !e.value.startsWith("{")
        ? e.value
        : compactFields(d) || (e.value === "" ? e.kind : e.value),
    tags: [],
    detail: null,
    fields,
    link: null,
    mono: false,
    raw: rawJson(d),
  };
}

/** True for events of the built-in detectors, which keep the compact one-line row. */
export const isCoreEvent = (e: DecoderEvent): boolean =>
  e.source === CORE_SOURCE && isCoreKind(e.kind);

/** The display model of a plugin event; any unknown kind gets the generic view. */
export function describeEvent(e: DecoderEvent): EventView {
  const d = eventData(e);
  switch (e.kind) {
    case "pocsag.message":
      return pocsag(e, d);
    case "flex.message":
      return flex(e, d);
    case "aprs.packet":
      return aprs(e, d);
    case M17_CALL_START:
    case M17_CALL_END:
      return m17(e, d) ?? generic(e, d);
    case DSD_CALL_START:
    case DSD_CALL_END:
      return dsd(e, d) ?? generic(e, d);
    case DRM_SIGNAL:
    case DRM_MODE:
    case DRM_SERVICE:
    case DRM_TEXT:
      return drm(e, d) ?? generic(e, d);
    case TETRA_CALL_START:
    case TETRA_CALL_END:
    case TETRA_SDS:
    case TETRA_STATUS:
    case TETRA_CELL:
    case TETRA_NEIGHBOUR:
      return tetra(e, d) ?? generic(e, d);
    case "rtl433.reading":
      return rtl433(e, d);
    case AIS_MESSAGE:
      return aisMessage(e, d);
    case AIS_VESSEL:
      return ais(e, d);
    case ACARS_MESSAGE:
      return acars(d);
    case VDL2_MESSAGE:
      return vdl2(d);
    case FT8_MESSAGE:
      return ft8(e, d);
    case WSPR_SPOT:
      return wspr(e, d);
    default:
      return generic(e, d);
  }
}

/** Height of a log row in px: compact for built-in kinds, two lines for plugin events. */
export const COMPACT_ROW_H = 32;
export const RICH_ROW_H = 52;

export const rowHeight = (e: DecoderEvent): number => (isCoreEvent(e) ? COMPACT_ROW_H : RICH_ROW_H);
