// The words for the application data of AIS binary messages: weather and water (IMO met/hydro),
// inland ship data and persons on board. Shared by the vessel panel and the event log. Pure.

import { compassName } from "../adsb/geo";
import { rec, type Row } from "../digital/aprsText";

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);

const deg = (v: number): string => `${v}° ${compassName(v)}`;

const MET: [key: string, label: string, show: (v: number) => string][] = [
  ["temperature_c", "Air temperature", (v) => `${v} °C`],
  ["dew_point_c", "Dew point", (v) => `${v} °C`],
  ["humidity_pct", "Humidity", (v) => `${v} %`],
  ["pressure_hpa", "Pressure", (v) => `${v} hPa`],
  ["wind_kmh", "Wind", (v) => `${Math.round(v)} km/h`],
  ["gust_kmh", "Gust", (v) => `${Math.round(v)} km/h`],
  ["wind_dir_deg", "Wind from", deg],
  ["gust_dir_deg", "Gust from", deg],
  ["visibility_km", "Visibility", (v) => `${v} km`],
  ["water_level_m", "Water level", (v) => `${v} m`],
  ["water_temp_c", "Water temperature", (v) => `${v} °C`],
  ["wave_height_m", "Wave height", (v) => `${v} m`],
  ["wave_period_s", "Wave period", (v) => `${v} s`],
  ["wave_dir_deg", "Waves from", deg],
  ["swell_height_m", "Swell height", (v) => `${v} m`],
  ["swell_period_s", "Swell period", (v) => `${v} s`],
  ["swell_dir_deg", "Swell from", deg],
  ["sea_state_bf", "Sea state", (v) => `${v} Bft`],
  ["salinity_permille", "Salinity", (v) => `${v} ‰`],
];

export function metRows(met: unknown): Row[] {
  const m = rec(met);
  if (m === null) return [];
  const rows: Row[] = [];
  const time = str(m.time);
  if (time !== null) rows.push(["Measured", time]);
  for (const [key, label, show] of MET) {
    const v = num(m[key]);
    if (v === null) continue;
    let text = show(v);
    if (key === "visibility_km" && m.visibility_greater === true) text = `over ${text}`;
    if (key === "pressure_hpa" && str(m.pressure_trend) !== null)
      text += `, ${String(m.pressure_trend)}`;
    if (key === "water_level_m" && str(m.water_level_trend) !== null)
      text += `, ${String(m.water_level_trend)}`;
    rows.push([label, text]);
  }
  for (const [i, c] of (Array.isArray(m.currents) ? m.currents : []).entries()) {
    const current = rec(c);
    const kmh = num(current?.kmh);
    if (current === null || kmh === null) continue;
    const to = num(current.dir_deg);
    const depth = num(current.depth_m);
    rows.push([
      depth !== null ? `Current at ${depth} m` : i === 0 ? "Surface current" : `Current ${i + 1}`,
      to === null ? `${kmh} km/h` : `${kmh} km/h towards ${deg(to)}`,
    ]);
  }
  if (str(m.precipitation) !== null) rows.push(["Precipitation", String(m.precipitation)]);
  if (m.ice === "yes") rows.push(["Ice", "yes"]);
  return rows;
}

export function inlandRows(inland: unknown): Row[] {
  const i = rec(inland);
  if (i === null) return [];
  const length = num(i.length_m);
  const beam = num(i.beam_m);
  const type = num(i.eri_type);
  const rows: [string, string | null][] = [
    ["European ID (ENI)", str(i.eni)],
    ["Inland type", str(i.eri_type_text) ?? (type === null ? null : `ERI ${type}`)],
    ["Convoy size", length === null ? null : `${length} m${beam === null ? "" : ` × ${beam} m`}`],
    ["Draught", num(i.draught_m) === null ? null : `${num(i.draught_m)} m`],
    ["Hazardous cargo", str(i.hazard)],
    ["Loading", str(i.load)],
  ];
  return rows.filter((r): r is Row => r[1] !== null);
}
