// The readable fields of an ACARS or VDL2 message beyond registration, flight and text: block
// bookkeeping, flight phase times, radio figures, link management (XID) parameters and the
// positions inside ADS-C reports. Only what the event carries is listed.

import { isRec, type Rec } from "../spectrum/api";

export interface DatalinkField {
  label: string;
  value: string;
  mono?: boolean;
}

export interface Position {
  lat: number;
  lon: number;
}

const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);

function collect() {
  const out: DatalinkField[] = [];
  const add = (label: string, value: string | number | null, mono = false) => {
    if (value !== null && value !== "") out.push({ label, value: String(value), mono });
  };
  return { out, add };
}

const unit = (v: unknown, suffix: string): string | null => {
  const n = num(v);
  return n === null ? null : `${n} ${suffix}`;
};

/** `1234` as acarsdec gives the flight phase times (UTC). */
const utc = (v: unknown): string | null => {
  const s = str(v);
  return s === null ? null : /^\d{4}$/.test(s) ? `${s.slice(0, 2)}:${s.slice(2)} UTC` : s;
};

const coords = (p: Position): string => `${p.lat.toFixed(4)}, ${p.lon.toFixed(4)}`;

function positionOf(v: unknown): Position | null {
  if (!isRec(v)) return null;
  const lat = num(v.lat);
  const lon = num(v.lon);
  if (lat === null || lon === null || Math.abs(lat) > 90 || Math.abs(lon) > 180) return null;
  return { lat, lon };
}

/** What the sublabel / block bookkeeping and the flight phase times say (ACARS and VDL2). */
export function messageFields(d: Rec): DatalinkField[] {
  const { out, add } = collect();
  add("Departure", str(d.depa), true);
  add("Destination", str(d.dsta), true);
  add("ETA", utc(d.eta));
  add("Out of gate", utc(d.gtout));
  add("Off ground", utc(d.wloff));
  add("On ground", utc(d.wlin));
  add("In gate", utc(d.gtin));
  add("Mode", str(d.mode), true);
  add("Block", str(d.block_id), true);
  const ack = str(d.ack);
  add("Acknowledges", ack === "!" ? "negative acknowledgement" : ack, true);
  add("Message sequence", str(d.msgno_seq), true);
  add("Sublabel", str(d.sublabel), true);
  add("MFI", str(d.mfi), true);
  add("More blocks follow", d.more === true ? "yes" : null);
  add("Last block", d.end === true ? "yes" : null);
  add("Reassembly", str(d.reassembly));
  add("Errors corrected", num(d.errors_corrected));
  return out;
}

/** How well the frame was received. */
export function radioFields(d: Rec): DatalinkField[] {
  const { out, add } = collect();
  add("Noise", unit(d.noise, "dB"));
  const level = num(d.level);
  const noise = num(d.noise);
  add(
    "SNR",
    level === null || noise === null ? null : `${(level - noise).toFixed(1)} dB (derived)`,
  );
  add("Frequency skew", unit(d.freq_skew, "ppm"));
  add("Burst length", unit(d.burst_len_octets, "octets"));
  add("Header bits fixed", num(d.hdr_bits_fixed));
  add("Octets fixed by FEC", num(d.fec_corrections));
  return out;
}

/** The AVLC frame: kind, air or ground, sequence numbers. */
export function frameFields(d: Rec): DatalinkField[] {
  const { out, add } = collect();
  const status = str(d.aircraft_status);
  add("Aircraft", status);
  add("Frame", [str(d.frame), str(d.cmd)].filter(Boolean).join(" ") || null, true);
  add("Command / response", str(d.cr));
  const rseq = num(d.rseq);
  const sseq = num(d.sseq);
  add("Sequence (r / s)", rseq === null || sseq === null ? null : `${rseq} / ${sseq}`, true);
  add("Poll / final", d.poll === true || d.pf === true ? "set" : null);
  return out;
}

/** Ground station, airports, positions and frequencies of an XID frame. */
export function xidFields(d: Rec): DatalinkField[] {
  const { out, add } = collect();
  const xid = d.xid;
  if (!isRec(xid)) return out;
  add("Link management", str(xid.descr) ?? str(xid.type));
  const gs = positionOf(xid.gs_location);
  add("Ground station position", gs === null ? null : coords(gs), true);
  const ac = positionOf(xid.ac_location);
  if (ac !== null) {
    const alt = isRec(xid.ac_location) ? num(xid.ac_location.alt_ft) : null;
    add("Aircraft position", `${coords(ac)}${alt === null ? "" : ` at ${alt} ft`}`, true);
  }
  add("Destination airport", str(xid.dst_airport), true);
  add("Nearest airport", str(xid.nearest_airport_id), true);
  add("Airports covered", str(xid.airport_coverage), true);
  add("Autotune to", unit(xid.autotune_mhz, "MHz"));
  if (Array.isArray(xid.frequencies)) {
    const list = xid.frequencies.flatMap((f) => {
      if (!isRec(f) || num(f.mhz) === null) return [];
      const station = str(f.gs);
      return [`${num(f.mhz)?.toFixed(3)} MHz${station === null ? "" : ` (${station})`}`];
    });
    add("Frequencies offered", list.join(", ") || null);
  }
  for (const [key, name] of [
    ["alternate_ground_stations", "Alternate ground stations"],
    ["replacement_ground_stations", "Replacement ground stations"],
  ] as const) {
    const list = xid[key];
    if (Array.isArray(list))
      add(name, list.filter((x) => str(x) !== null).join(", ") || null, true);
  }
  return out;
}

/** The aircraft's own position from an XID frame. */
export const xidPosition = (d: Rec): Position | null =>
  isRec(d.xid) ? positionOf(d.xid.ac_location) : null;

/** The first member called `key` anywhere inside `v` (libacars nests its trees differently). */
function find(v: unknown, key: string, depth = 0): unknown {
  if (depth > 12) return undefined;
  if (isRec(v) && v[key] !== undefined) return v[key];
  const children = Array.isArray(v) ? v : isRec(v) ? Object.values(v) : [];
  for (const child of children) {
    const hit = find(child, key, depth + 1);
    if (hit !== undefined) return hit;
  }
  return undefined;
}

/** The ADS-C report libacars decoded (ARINC 622), if the message holds one. */
function adsc(d: Rec): unknown {
  return find(d.decoded, "adsc");
}

const basicReport = (report: unknown): unknown =>
  find(report, "basic_report") ?? find(report, "emerg_basic_report");

/** Where the aircraft said it was in an ADS-C report. */
export function adscPosition(d: Rec): Position | null {
  return positionOf(basicReport(adsc(d)));
}

/** The readable parts of an ADS-C report: position, motion, waypoints and weather. */
export function adscFields(d: Rec): DatalinkField[] {
  const { out, add } = collect();
  const report = adsc(d);
  if (report === undefined) return out;
  const basic = basicReport(report);
  const at = positionOf(basic);
  if (at !== null && isRec(basic)) {
    const alt = num(basic.alt);
    add("ADS-C position", `${coords(at)}${alt === null ? "" : ` at ${alt} ft`}`, true);
  }
  if (find(report, "emerg_basic_report") !== undefined) add("ADS-C emergency report", "yes");
  const earth = find(report, "earth_ref_data");
  if (isRec(earth)) {
    add("ADS-C ground speed", unit(earth.gnd_spd_kts, "kt"));
    add("ADS-C true track", earth.true_trk_valid === false ? null : unit(earth.true_trk_deg, "°"));
    add("ADS-C vertical speed", unit(earth.vspd_ftmin, "ft/min"));
  }
  const air = find(report, "air_ref_data");
  if (isRec(air)) {
    add("ADS-C Mach", num(air.spd_mach));
    add("ADS-C true heading", air.true_hdg_valid === false ? null : unit(air.true_hdg_deg, "°"));
  }
  const meteo = find(report, "meteo_data");
  if (isRec(meteo)) {
    const speed = num(meteo.wind_spd_kts);
    const dir = meteo.wind_dir_valid === false ? null : num(meteo.wind_dir_true_deg);
    add(
      "ADS-C wind",
      speed === null ? null : `${dir === null ? "" : `${Math.round(dir)}° at `}${speed} kt`,
    );
    add("ADS-C temperature", unit(meteo.temp_c, "°C"));
  }
  for (const [key, name] of [
    ["next_wpt", "Next waypoint"],
    ["next_next_wpt", "Waypoint after that"],
  ] as const) {
    const wpt = find(report, key);
    const where = positionOf(wpt);
    if (where !== null && isRec(wpt)) {
      const alt = num(wpt.alt);
      add(name, `${coords(where)}${alt === null ? "" : ` at ${alt} ft`}`, true);
    }
  }
  return out;
}
