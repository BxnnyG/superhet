// What the vessel panel says about a vessel beyond the raw fields: texts for codes (cargo class,
// message types, rate of turn), the ETA, the hull outline and the colour scale of the track. Pure,
// so each is tested on its own. The decoder already gives the ship type and the status as text.

import { distanceKm } from "../adsb/geo";
import type { HullDims, TrackPoint } from "./model";

/** The second digit of ship types 20 to 89 says what dangerous cargo is aboard (ITU-R M.1371-5). */
export function cargoClassText(shipType: number | null): string | null {
  if (shipType === null) return null;
  const family = Math.floor(shipType / 10);
  if (shipType < 20 || shipType > 89 || family === 3 || family === 5) return null;
  const digit = shipType % 10;
  switch (digit) {
    case 1:
      return "Dangerous goods, category X (major hazard)";
    case 2:
      return "Dangerous goods, category Y";
    case 3:
      return "Dangerous goods, category Z";
    case 4:
      return "Dangerous goods, category OS (other substances)";
    case 0:
    case 9:
      // "All ships of this type" and "no additional information" say nothing worth a row.
      return null;
    default:
      return "Reserved for future use";
  }
}

/** AIS message types the plugin decodes (ITU-R M.1371-5), as shown in "Message types heard". */
export const MESSAGE_TYPE_TEXT: Readonly<Record<number, string>> = {
  1: "Position report (class A, scheduled)",
  2: "Position report (class A, assigned)",
  3: "Position report (class A, on request)",
  4: "Base station report",
  5: "Static and voyage data (class A)",
  9: "Position report of a SAR aircraft",
  11: "UTC and date response",
  18: "Position report (class B)",
  19: "Extended position report (class B)",
  21: "Aid-to-navigation report",
  24: "Static data (class B)",
  27: "Long-range position report",
};

/** "Position report" for a type, else "Type 8". */
export const messageTypeText = (type: number): string => MESSAGE_TYPE_TEXT[type] ?? `Type ${type}`;

/** The vessel's rate of turn as words: "Steady", "Turning to starboard at 12°/min". */
export function rateOfTurnText(rot: number | null): string | null {
  if (rot === null) return null;
  const magnitude = Math.abs(rot);
  if (magnitude < 0.5) return "Steady";
  const side = rot > 0 ? "starboard" : "port";
  // 720 degrees per minute is what the transponder sends for "faster than 5 degrees per 30 s".
  const rate = magnitude >= 720 ? "more than 10°/min" : `${Math.round(magnitude)}°/min`;
  return `Turning to ${side} at ${rate}`;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** The ETA the decoder reports (`MM-DD HH:MM`, UTC, no year) as "24 Nov 18:30 UTC". */
export function formatEta(eta: string | null): string | null {
  if (eta === null) return null;
  const m = /^(\d{2})-(\d{2})(?: (\d{2}):(\d{2}))?$/.exec(eta);
  if (m === null) return eta;
  const month = MONTHS[Number(m[1]) - 1];
  if (month === undefined) return eta;
  const day = Number(m[2]);
  return m[3] === undefined ? `${day} ${month}` : `${day} ${month} ${m[3]}:${m[4]} UTC`;
}

// ---- hull outline ----

/** A point of the hull in metres: `x` towards starboard, `y` towards the stern, from the antenna. */
export type HullPoint = readonly [x: number, y: number];

/**
 * The outline of a ship in plan view from its reference-point distances: a hull with a pointed
 * bow, the sides straight back to the stern. The antenna is the origin.
 */
export function hullOutline(
  d: Pick<HullDims, "bow" | "stern" | "port" | "starboard">,
): HullPoint[] {
  const length = d.bow + d.stern;
  const centre = (d.starboard - d.port) / 2;
  // The bow is pointed over the front quarter, the rest of the hull has straight sides.
  const shoulder = -d.bow + 0.25 * length;
  return [
    [-d.port, d.stern],
    [-d.port, shoulder],
    [centre, -d.bow],
    [d.starboard, shoulder],
    [d.starboard, d.stern],
  ];
}

/** The hull's corners as latitude / longitude for a vessel at `lat`/`lon` pointing `headingDeg`. */
export function hullLatLngs(
  d: Pick<HullDims, "bow" | "stern" | "port" | "starboard">,
  lat: number,
  lon: number,
  headingDeg: number,
): [number, number][] {
  const h = (headingDeg * Math.PI) / 180;
  const metresPerDegree = 111_320;
  const cosLat = Math.max(0.01, Math.cos((lat * Math.PI) / 180));
  return hullOutline(d).map(([x, y]) => {
    const forward = -y;
    const east = forward * Math.sin(h) + x * Math.cos(h);
    const north = forward * Math.cos(h) - x * Math.sin(h);
    return [lat + north / metresPerDegree, lon + east / (metresPerDegree * cosLat)];
  });
}

// ---- track colour ----

/** Speed bands of the track colour, knots (the lower bound belongs to the band). */
export const SPEED_BANDS: readonly { fromKn: number; color: string }[] = [
  { fromKn: 0, color: "#9ca3af" },
  { fromKn: 0.5, color: "#38bdf8" },
  { fromKn: 5, color: "#34d399" },
  { fromKn: 10, color: "#facc15" },
  { fromKn: 15, color: "#fb923c" },
  { fromKn: 20, color: "#f87171" },
];

/** The colour of a track segment sailed at `kn` (grey when the speed is unknown). */
export function speedColor(kn: number | null): string {
  if (kn === null) return "#9ca3af";
  let color = "#9ca3af";
  for (const band of SPEED_BANDS) if (kn >= band.fromKn) color = band.color;
  return color;
}

/** Length of the drawn track in kilometres. */
export function trackKm(track: readonly TrackPoint[]): number {
  let km = 0;
  for (let i = 1; i < track.length; i++) {
    const a = track[i - 1];
    const b = track[i];
    if (a !== undefined && b !== undefined) km += distanceKm(a, b);
  }
  return km;
}
