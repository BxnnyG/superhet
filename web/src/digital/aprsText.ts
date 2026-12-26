// The words for what an APRS packet carries beyond a position: weather, telemetry and station
// data. Shared by the map's station panel and the event log. Pure.

export type Row = [label: string, value: string];
type Rec = Record<string, unknown>;

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
export const rec = (v: unknown): Rec | null =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Rec) : null;
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
/** At most two decimals, without trailing zeros. */
const fmt = (v: number): string => String(Math.round(v * 100) / 100);

const WEATHER: [key: string, label: string, unit: string][] = [
  ["temperature_c", "Temperature", " °C"],
  ["wind_kmh", "Wind", " km/h"],
  ["gust_kmh", "Gust", " km/h"],
  ["wind_dir_deg", "Wind from", "°"],
  ["humidity_pct", "Humidity", " %"],
  ["pressure_hpa", "Pressure", " hPa"],
  ["rain_1h_mm", "Rain, 1 h", " mm"],
  ["rain_24h_mm", "Rain, 24 h", " mm"],
  ["rain_midnight_mm", "Rain today", " mm"],
  ["snow_24h_mm", "Snow, 24 h", " mm"],
  ["luminosity_wm2", "Sunlight", " W/m²"],
  ["rain_counter", "Rain counter", ""],
];

export function weatherRows(weather: unknown): Row[] {
  const w = rec(weather);
  if (w === null) return [];
  return WEATHER.flatMap(([key, label, unit]): Row[] => {
    const v = num(w[key]);
    return v === null ? [] : [[label, `${fmt(v)}${unit}`]];
  });
}

/** What the station's `PARM.`, `UNIT.`, `EQNS.` and `BITS.` messages say about its channels. */
export interface TelemetryDef {
  names: string[];
  units: string[];
  coefficients: number[];
  sense: string | null;
  project: string | null;
}

export const NO_DEF: TelemetryDef = {
  names: [],
  units: [],
  coefficients: [],
  sense: null,
  project: null,
};

/** `def` with one more definition message applied. */
export function addDefinition(def: TelemetryDef, message: unknown): TelemetryDef {
  const m = rec(message);
  if (m === null) return def;
  const strings = (v: unknown) => list(v).map((x) => (typeof x === "string" ? x : ""));
  switch (m.kind) {
    case "PARM":
      return { ...def, names: strings(m.names) };
    case "UNIT":
      return { ...def, units: strings(m.units) };
    case "EQNS":
      return { ...def, coefficients: list(m.coefficients).map((x) => num(x) ?? 0) };
    case "BITS":
      return { ...def, sense: str(m.sense), project: str(m.project) };
    default:
      return def;
  }
}

/** The channels of a telemetry report, scaled and named as far as the station has said how. */
export function telemetryRows(telemetry: unknown, def: TelemetryDef = NO_DEF): Row[] {
  const t = rec(telemetry);
  if (t === null) return [];
  const rows: Row[] = [];
  const seq = str(t.seq);
  if (seq !== null) rows.push(["Sequence", seq]);
  list(t.analog).forEach((raw, i) => {
    const v = num(raw);
    if (v === null) return;
    const [a, b, c] = def.coefficients.slice(i * 3, i * 3 + 3);
    const value = a !== undefined && b !== undefined && c !== undefined ? a * v * v + b * v + c : v;
    const unit = def.units[i];
    rows.push([def.names[i] || `Analog ${i + 1}`, unit ? `${fmt(value)} ${unit}` : fmt(value)]);
  });
  const bits = str(t.bits);
  if (bits !== null) {
    // Without names or labels for them the bits are shown as sent; else only the described ones.
    if (def.names.length <= 5 && def.units.length <= 5) rows.push(["Digital", bits]);
    else {
      [...bits].forEach((bit, i) => {
        // The sense says which level means "active"; units 6 to 13 are the labels then.
        if (!def.names[i + 5] && !def.units[i + 5]) return;
        const active = bit === (def.sense?.[i] ?? "1");
        const label = def.units[i + 5] || "on";
        rows.push([def.names[i + 5] || `Bit ${i + 1}`, active ? label : `not ${label}`]);
      });
    }
  }
  return rows;
}

export function phgText(phg: unknown): string | null {
  const p = rec(phg);
  if (p === null) return null;
  const parts = [
    num(p.power_w) === null ? null : `${num(p.power_w)} W`,
    num(p.height_m) === null ? null : `antenna ${num(p.height_m)} m high`,
    num(p.gain_db) === null ? null : `${num(p.gain_db)} dB gain`,
    num(p.direction_deg) === null ? "omni" : `towards ${num(p.direction_deg)}°`,
    num(p.range_km) === null ? null : `about ${num(p.range_km)} km range`,
  ];
  return parts.filter((x): x is string => x !== null).join(", ") || null;
}

const AMBIGUITY = ["", "0.1′", "1′", "10′", "1°", "10°", "10°", "10°"];

export function ambiguityText(digits: unknown): string | null {
  const n = num(digits);
  return n === null || n < 1 ? null : `blurred by the sender (about ${AMBIGUITY[n] ?? "10°"})`;
}
