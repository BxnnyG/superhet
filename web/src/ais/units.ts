// The speed unit of the AIS view. Ships are used to knots, everybody else reads km/h; the choice is
// kept in localStorage (this browser's profile, like the other view preferences) and applies to the
// list, the panel, the labels and the legend. The value in the other unit goes into the tooltip.

import { KMH_PER_KN } from "./format";
import { SPEED_BANDS } from "./info";

export const SPEED_UNITS = ["kn", "kmh"] as const;
export type SpeedUnit = (typeof SPEED_UNITS)[number];

export const SPEED_UNIT_LABEL: Record<SpeedUnit, string> = { kn: "kn", kmh: "km/h" };

export const UNITS_KEY = "superhet.ais.units.v1";
export const DEFAULT_UNIT: SpeedUnit = "kn";

export function loadUnit(storage: Pick<Storage, "getItem"> = window.localStorage): SpeedUnit {
  try {
    const raw = storage.getItem(UNITS_KEY);
    return SPEED_UNITS.find((u) => u === raw) ?? DEFAULT_UNIT;
  } catch {
    return DEFAULT_UNIT;
  }
}

export function saveUnit(
  unit: SpeedUnit,
  storage: Pick<Storage, "setItem"> = window.localStorage,
): void {
  try {
    storage.setItem(UNITS_KEY, unit);
  } catch {
    // Not persisted; the choice still applies now.
  }
}

/** A speed in the chosen unit and, for the tooltip, in the other one. */
export interface SpeedText {
  /** "12.3 kn" */
  text: string;
  /** "22.8 km/h" */
  other: string;
}

const one = (kn: number, unit: SpeedUnit): string =>
  unit === "kn" ? `${kn.toFixed(1)} kn` : `${(kn * KMH_PER_KN).toFixed(1)} km/h`;

/** A speed over ground (knots from the decoder) in `unit`; null when unknown. */
export function speedText(kn: number | null, unit: SpeedUnit): SpeedText | null {
  if (kn === null) return null;
  return { text: one(kn, unit), other: one(kn, unit === "kn" ? "kmh" : "kn") };
}

/** The legend of the track colours: each band's colour and its range in the chosen unit. */
export function speedLegend(unit: SpeedUnit): { color: string; label: string }[] {
  const bound = (kn: number): string =>
    unit === "kn" ? String(kn) : String(Math.round(kn * KMH_PER_KN));
  const name = SPEED_UNIT_LABEL[unit];
  return SPEED_BANDS.map((band, i) => {
    const next = SPEED_BANDS[i + 1];
    const label =
      next === undefined
        ? `over ${bound(band.fromKn)} ${name}`
        : i === 0
          ? `under ${bound(next.fromKn)} ${name}`
          : `${bound(band.fromKn)} to ${bound(next.fromKn)} ${name}`;
    return { color: band.color, label };
  });
}
