// The decoder history filter form and its translation to the API's filter.

import type { HistoryFilter, HistoryOrder } from "./historyApi";
import { parseLocalDateTime, type RangePreset } from "./auditFilter";

export interface HistoryForm {
  range: RangePreset;
  /** `datetime-local` values (local time) for the custom range. */
  from: string;
  to: string;
  source: string;
  kind: string;
  device: string;
  vfo: string;
  /** Frequency range in MHz as typed. */
  freqMin: string;
  freqMax: string;
  text: string;
  identifier: string;
  order: HistoryOrder;
}

export const EMPTY_HISTORY_FORM: HistoryForm = {
  range: "7d",
  from: "",
  to: "",
  source: "",
  kind: "",
  device: "",
  vfo: "",
  freqMin: "",
  freqMax: "",
  text: "",
  identifier: "",
  order: "newest",
};

const HOUR_MS = 3_600_000;
const PRESET_MS: Record<string, number> = {
  "1h": HOUR_MS,
  "24h": 24 * HOUR_MS,
  "7d": 7 * 24 * HOUR_MS,
  "30d": 30 * 24 * HOUR_MS,
};

/** Hz for a typed MHz value (`439.9875`, `439,9875`); null for empty or invalid input. */
export function mhzToHz(text: string): number | null {
  const t = text.trim().replace(",", ".");
  if (t === "" || !/^\d+(\.\d+)?$/.test(t)) return null;
  const hz = Math.round(Number(t) * 1e6);
  return Number.isFinite(hz) ? hz : null;
}

/** Why the form cannot be applied, or null. */
export function historyProblem(f: HistoryForm): string | null {
  if (f.range === "custom") {
    const from = parseLocalDateTime(f.from);
    const to = parseLocalDateTime(f.to);
    if (from !== null && to !== null && from >= to) return "The end must be after the start.";
  }
  if (f.vfo.trim() !== "" && !/^\d{1,6}$/.test(f.vfo.trim())) return "VFO is a number.";
  for (const text of [f.freqMin, f.freqMax]) {
    if (text.trim() !== "" && mhzToHz(text) === null) return "Frequencies are numbers in MHz.";
  }
  const lo = mhzToHz(f.freqMin);
  const hi = mhzToHz(f.freqMax);
  if (lo !== null && hi !== null && lo > hi) return "The upper frequency is below the lower one.";
  return null;
}

/** The API filter for the form; `now` makes the relative presets testable. */
export function toHistoryFilter(f: HistoryForm, now: number = Date.now()): HistoryFilter {
  const out: HistoryFilter = { order: f.order };
  if (f.range === "custom") {
    const from = parseLocalDateTime(f.from);
    const to = parseLocalDateTime(f.to);
    if (from !== null) out.fromMs = from;
    if (to !== null) out.toMs = to;
  } else if (f.range !== "all") {
    const span = PRESET_MS[f.range];
    if (span !== undefined) out.fromMs = now - span;
  }
  if (f.source !== "") out.source = f.source;
  if (f.kind !== "") out.kind = f.kind;
  if (f.device !== "") out.device = f.device;
  if (f.vfo.trim() !== "") out.vfo = Number(f.vfo.trim());
  const lo = mhzToHz(f.freqMin);
  const hi = mhzToHz(f.freqMax);
  if (lo !== null) out.freqMinHz = lo;
  if (hi !== null) out.freqMaxHz = hi;
  if (f.text.trim() !== "") out.text = f.text.trim();
  if (f.identifier.trim() !== "") out.identifier = f.identifier.trim();
  return out;
}

/** How many filters besides the time range and the order are set. */
export function activeHistoryFilters(f: HistoryForm): number {
  return [
    f.range !== EMPTY_HISTORY_FORM.range,
    f.source,
    f.kind,
    f.device,
    f.vfo.trim(),
    f.freqMin.trim(),
    f.freqMax.trim(),
    f.text.trim(),
    f.identifier.trim(),
  ].filter((v) => v !== "" && v !== false).length;
}

/** `org.superhet.decoder.pocsag` -> `pocsag`; other ids stay as they are. */
export function shortSource(id: string): string {
  return id.startsWith("org.superhet.decoder.") ? id.slice("org.superhet.decoder.".length) : id;
}
