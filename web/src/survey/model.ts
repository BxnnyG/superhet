// Pure helpers of the band survey views: formatting, heat map raster, hop statistics.

import type { Heatmap, SurveyChannel, SurveyHop, SurveyStatus } from "./api";

export function formatMhz(hz: number): string {
  const text = (hz / 1e6).toFixed(6).replace(/0+$/, "");
  return `${text.endsWith(".") ? `${text}0` : text} MHz`;
}

/** "3 min", "5 h", "2.4 days": a coarse span for estimates and ages. */
export function formatSpan(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "-";
  if (seconds < 90) return `${Math.round(seconds)} s`;
  if (seconds < 90 * 60) return `${Math.round(seconds / 60)} min`;
  if (seconds < 36 * 3600) return `${(seconds / 3600).toFixed(1).replace(/\.0$/, "")} h`;
  return `${(seconds / 86400).toFixed(1).replace(/\.0$/, "")} days`;
}

export function formatAgo(ms: number | null, now: number): string {
  if (ms === null) return "never";
  const s = Math.max(0, (now - ms) / 1000);
  return s < 5 ? "just now" : `${formatSpan(s)} ago`;
}

export function percent(share: number): string {
  if (share <= 0) return "0 %";
  if (share < 0.01) return "<1 %";
  return `${Math.round(share * 100)} %`;
}

/** What a waiting survey says it waits for. */
export function waitingText(reason: string): string {
  switch (reason) {
    case "viewers":
      return "Waiting: somebody is watching or listening to the device";
    case "decoder":
      return "Waiting: a decoder uses the device";
    case "locked":
      return "Waiting: the tuning is locked (user, exclusive plugin or scanner)";
    case "cooldown":
    case "user":
      return "Waiting: a user just used the device; resumes after the quiet time";
    case "starting":
      return "Starting";
    default:
      return reason === "" ? "Waiting" : `Waiting: ${reason}`;
  }
}

/** Headline of the run state. */
export function statusLine(s: SurveyStatus | null): string {
  if (s === null) return "The device daemon does not answer";
  if (s.state === "off") return "Not running";
  if (s.state === "waiting") return waitingText(s.waitingFor);
  if (s.phase === "discovery") return `Discovery sweep ${s.discoveryDone} of ${s.hops} hops`;
  return "Watching (long dwell, rotating through all hops)";
}

/** Share of the discovery sweep that is done, 0..1. */
export function discoveryProgress(s: SurveyStatus): number {
  return s.hops === 0 ? 0 : Math.min(1, s.discoveryDone / s.hops);
}

/** Total seconds a hop was observed (discovery plus long watch). */
export function observedTotal(h: SurveyHop): number {
  return h.discoveryS + h.watchedS;
}

export interface HopSummary {
  hops: number;
  neverWatched: number;
  watchedS: number;
  oldestWatchMs: number | null;
}

export function summariseHops(hops: readonly SurveyHop[]): HopSummary {
  let never = 0;
  let total = 0;
  let oldest: number | null = null;
  for (const h of hops) {
    total += h.watchedS;
    if (h.lastWatchedMs === null) never += 1;
    else if (oldest === null || h.lastWatchedMs < oldest) oldest = h.lastWatchedMs;
  }
  return { hops: hops.length, neverWatched: never, watchedS: total, oldestWatchMs: oldest };
}

export interface Raster {
  /** Columns (frequency cells), rows (hours, oldest first). */
  cols: number;
  rows: number;
  /** Row-major shares 0..1, NaN where nothing was observed. */
  values: Float32Array;
  firstHourMs: number;
}

/** Rasterise heat cells into `cols` columns for `[fromHz, toHz]` and `hours` rows ending now. */
export function rasterise(
  map: Heatmap,
  fromHz: number,
  toHz: number,
  hours: number,
  now: number,
  cols: number,
): Raster {
  const rows = Math.max(1, hours);
  const values = new Float32Array(cols * rows).fill(Number.NaN);
  const hourMs = 3_600_000;
  const lastHour = Math.floor(now / hourMs) * hourMs;
  const firstHourMs = lastHour - (rows - 1) * hourMs;
  const span = toHz - fromHz;
  for (const c of map.cells) {
    const row = Math.round((c.hourMs - firstHourMs) / hourMs);
    if (row < 0 || row >= rows) continue;
    const f = c.cell * map.cellHz;
    const lo = Math.floor(((f - fromHz) / span) * cols);
    const hi = Math.floor(((f + map.cellHz - 1 - fromHz) / span) * cols);
    for (let col = Math.max(0, lo); col <= Math.min(cols - 1, hi); col++) {
      const i = row * cols + col;
      const old = values[i];
      values[i] = old === undefined || Number.isNaN(old) ? c.share : Math.max(old, c.share);
    }
  }
  return { cols, rows, values, firstHourMs };
}

/** Colour of a share (0..1) on the dark surface: transparent to accent to warm. */
export function heatColor(share: number): string {
  if (Number.isNaN(share)) return "rgba(0,0,0,0)";
  const t = Math.min(1, Math.max(0, share));
  if (t === 0) return "rgba(120,130,160,0.10)";
  const hue = 220 - 190 * t;
  return `hsl(${Math.round(hue)} 85% ${Math.round(38 + 22 * t)}%)`;
}

const CLASS_TONE: Record<string, "accent" | "success" | "warn" | "neutral"> = {
  tetra: "accent",
  pocsag: "accent",
  dmr: "accent",
  pmr446_digital: "accent",
};

export function classTone(c: SurveyChannel): "accent" | "success" | "warn" | "neutral" {
  if (c.cls.startsWith("unknown")) return "warn";
  if (c.confidence >= 0.8) return "success";
  return CLASS_TONE[c.cls] ?? "neutral";
}

export function confidenceText(c: number): string {
  return `${Math.round(c * 100)} %`;
}

/** Suggested VFO mode as the receiver names it, or null when the class cannot be listened to. */
export function vfoModeOf(mode: string | null): "nfm" | "am" | "wfm" | null {
  return mode === "nfm" || mode === "am" || mode === "wfm" ? mode : null;
}
