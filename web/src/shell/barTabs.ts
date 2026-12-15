// Which inspector tabs sit on the phone's bottom bar. Eleven tabs do not fit a 375 px screen, so
// the bar shows a few pinned ones and a "More" button for the rest. The pins are a preference of
// this browser profile (localStorage, like the other display preferences).

import { INSPECTOR_TABS, type InspectorTab } from "./inspector";

/** Pinned tabs on the bar, next to the "More" button. */
export const BAR_SLOTS = 4;
export const DEFAULT_PINS: readonly InspectorTab[] = [
  "receiver",
  "bookmarks",
  "scanner",
  "decoders",
];
export const BAR_PINS_KEY = "superhet.mobile.bar.v1";

export function loadPins(storage: Pick<Storage, "getItem"> = window.localStorage): InspectorTab[] {
  try {
    const raw: unknown = JSON.parse(storage.getItem(BAR_PINS_KEY) ?? "null");
    if (!Array.isArray(raw)) return [...DEFAULT_PINS];
    const pins = raw.filter(
      (t, i): t is InspectorTab =>
        INSPECTOR_TABS.some((known) => known === t) && raw.indexOf(t) === i,
    );
    return pins.length > 0 ? pins.slice(0, BAR_SLOTS) : [...DEFAULT_PINS];
  } catch {
    return [...DEFAULT_PINS];
  }
}

export function savePins(
  pins: readonly InspectorTab[],
  storage: Pick<Storage, "setItem"> = window.localStorage,
): void {
  try {
    storage.setItem(BAR_PINS_KEY, JSON.stringify(pins));
  } catch {
    // Not persisted; the choice still applies for this session.
  }
}

/**
 * The tabs the bar shows: the pins the viewer may see, in tab order; a role that cannot see some
 * pins (guests have no bookmarks) gets the next default tabs instead so the bar never shrinks.
 */
export function barTabs(
  pins: readonly InspectorTab[],
  visible: readonly InspectorTab[],
): InspectorTab[] {
  const shown = pins.filter((t) => visible.includes(t));
  for (const t of [...DEFAULT_PINS, ...visible]) {
    if (shown.length >= Math.min(BAR_SLOTS, pins.length)) break;
    if (visible.includes(t) && !shown.includes(t)) shown.push(t);
  }
  return INSPECTOR_TABS.filter((t) => shown.includes(t));
}

/** Pin or unpin a tab. A full bar drops its oldest pin; the last pin cannot be removed. */
export function togglePin(pins: readonly InspectorTab[], tab: InspectorTab): InspectorTab[] {
  if (pins.includes(tab)) return pins.length > 1 ? pins.filter((t) => t !== tab) : [...pins];
  const next = [...pins, tab];
  return next.length > BAR_SLOTS ? next.slice(next.length - BAR_SLOTS) : next;
}
