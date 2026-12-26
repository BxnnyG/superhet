// Filtering and sorting of the vessel list: by type group, moving or moored, and the search text.
// Pure; the list and the map both draw `applyFilter`'s result.

import { distanceKm, type Point } from "../adsb/geo";
import {
  GROUP_LABEL,
  MOORED_BELOW_KN,
  displayName,
  groupOf,
  matches,
  type Vessel,
  type VesselGroup,
} from "./model";

export type Motion = "all" | "moving" | "moored";
export type SortKey = "recent" | "name" | "speed" | "distance";

export interface VesselFilter {
  query: string;
  group: VesselGroup | "all";
  motion: Motion;
}

export const NO_FILTER: VesselFilter = { query: "", group: "all", motion: "all" };

export const MOTION_LABEL: Record<Motion, string> = {
  all: "Moving and moored",
  moving: "Under way",
  moored: "Moored or anchored",
};

export const SORT_LABEL: Record<SortKey, string> = {
  recent: "Last heard",
  name: "Name",
  speed: "Speed",
  distance: "Distance",
};

/** Short names for the type select (the full ones are long). */
export const GROUP_SHORT: Record<VesselGroup, string> = {
  cargo: "Cargo",
  tanker: "Tanker",
  passenger: "Passenger",
  fishing: "Fishing",
  sailing: "Sailing",
  pleasure: "Pleasure craft",
  tug: "Tug / towing",
  highspeed: "High-speed craft",
  special: "Special craft",
  other: "Other / unknown",
  base: "Base station",
  aton: "Aid to navigation",
  sar: "SAR aircraft",
};

/** Order of the type select. */
export const GROUP_ORDER: readonly VesselGroup[] = Object.keys(GROUP_LABEL) as VesselGroup[];

/** Under way: moving at or above the dot threshold. Stations without a speed are neither. */
export const isMoving = (v: Pick<Vessel, "sogKn" | "status" | "cls">): boolean =>
  v.cls !== "base" &&
  v.cls !== "aton" &&
  v.sogKn !== null &&
  v.sogKn >= MOORED_BELOW_KN &&
  v.status !== 1 &&
  v.status !== 5;

/** Not moving: reports a speed below the threshold, or says "at anchor" / "moored". */
export const isMoored = (v: Pick<Vessel, "sogKn" | "status" | "cls">): boolean =>
  v.cls !== "base" &&
  v.cls !== "aton" &&
  (v.status === 1 || v.status === 5 || (v.sogKn !== null && v.sogKn < MOORED_BELOW_KN));

export const isFiltered = (f: VesselFilter): boolean =>
  f.query.trim() !== "" || f.group !== "all" || f.motion !== "all";

export function applyFilter(list: readonly Vessel[], f: VesselFilter): Vessel[] {
  return list.filter(
    (v) =>
      (f.group === "all" || groupOf(v) === f.group) &&
      (f.motion === "all" || (f.motion === "moving" ? isMoving(v) : isMoored(v))) &&
      matches(v, f.query),
  );
}

/** A sorted copy; ties fall back to the newest first. Distance needs the receiver position. */
export function sortVessels(
  list: readonly Vessel[],
  key: SortKey,
  receiver: Point | null = null,
): Vessel[] {
  const byRecent = (a: Vessel, b: Vessel): number => b.lastHeardMs - a.lastHeardMs;
  const out = [...list];
  if (key === "recent") return out.sort(byRecent);
  if (key === "name") {
    return out.sort(
      (a, b) =>
        displayName(a).localeCompare(displayName(b), undefined, { numeric: true }) ||
        byRecent(a, b),
    );
  }
  if (key === "distance") {
    const km = (v: Vessel): number =>
      receiver === null || v.lat === null || v.lon === null
        ? Number.MAX_VALUE
        : distanceKm(receiver, { lat: v.lat, lon: v.lon });
    return out.sort((a, b) => km(a) - km(b) || byRecent(a, b));
  }
  return out.sort((a, b) => (b.sogKn ?? -1) - (a.sogKn ?? -1) || byRecent(a, b));
}

/** How many vessels of each group are in `list` (for the select's counts). */
export function groupCounts(list: readonly Vessel[]): Map<VesselGroup, number> {
  const counts = new Map<VesselGroup, number>();
  for (const v of list) counts.set(groupOf(v), (counts.get(groupOf(v)) ?? 0) + 1);
  return counts;
}
