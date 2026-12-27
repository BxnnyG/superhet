// Display helpers of the recordings UI.

import { formatMhz } from "../format";
import type { IqRingStatus, Recording } from "./api";

/** `1:05`, `12:03`, `1:02:03` for a duration in milliseconds. */
export function formatClock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${two(m)}:${two(sec)}` : `${m}:${two(sec)}`;
}

/** `512 B`, `3.4 MB`, `1.20 GB`. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2)} ${units[i]}`;
}

export const isRunning = (r: Recording) => r.state === "recording";

/** The recording a record button should show as running for this VFO, if any. */
export function runningFor(items: readonly Recording[], vfoId: number): Recording | null {
  return items.find((r) => isRunning(r) && r.vfo === vfoId) ?? null;
}

const SOURCE_LABEL = { manual: "", replay: "Replay", scanner: "Scanner hit" } as const;

/** Short context line of a row: frequency, mode, source. */
export function subtitle(r: Recording): string {
  const parts: string[] = [];
  if (r.freqHz !== null) parts.push(formatMhz(r.freqHz));
  if (r.mode !== null) parts.push(r.mode.toUpperCase());
  if (r.kind === "iq") parts.push("IQ");
  const source = SOURCE_LABEL[r.source];
  if (source !== "") parts.push(source);
  parts.push(r.device);
  return parts.join(" · ");
}

export const STATE_TEXT: Record<Recording["state"], string> = {
  recording: "Recording",
  done: "Done",
  interrupted: "Interrupted",
  failed: "Failed",
};

/** The replay lengths offered, limited to what the server buffers. */
export function replayChoices(bufferSeconds: number): number[] {
  return [10, 30, 60].filter((s) => s <= bufferSeconds);
}

/** Why a recording ended, in plain words (from `meta.end_reason`). */
export function endReason(r: Recording): string | null {
  switch (r.meta.end_reason) {
    case "limit":
      return "Stopped at its size or time limit.";
    case "quota":
      return "Stopped: the recordings quota is used up.";
    case "disk_full":
      return "Stopped: the disk is nearly full.";
    case "shutdown":
      return "Stopped because the server shut down.";
    case "stream_ended":
      return "Ended: the receiver stopped sending.";
    case "silence":
      return "Ended after the signal stopped.";
    case "error":
      return "Stopped by a storage error.";
    case "gap":
      return "Incomplete: samples are missing.";
    case "overrun":
      return "Incomplete: the disk was too slow and the IQ ring overwrote the rest.";
    default:
      return null;
  }
}

/** What is missing in a recording, from `meta.gaps`; null when nothing is. */
export function gapSummary(r: Recording): { text: string; lines: string[] } | null {
  const gaps = Array.isArray(r.meta.gaps) ? r.meta.gaps : [];
  const valid = gaps.flatMap((g: unknown) => {
    const { at_ms, unix_ms, length_ms } = (g ?? {}) as Record<string, unknown>;
    return typeof at_ms === "number" && typeof unix_ms === "number" && typeof length_ms === "number"
      ? [{ at: at_ms, unix: unix_ms, length: length_ms }]
      : [];
  });
  if (valid.length === 0) return null;
  const total =
    typeof r.meta.gap_ms === "number" ? r.meta.gap_ms : valid.reduce((sum, g) => sum + g.length, 0);
  const count = valid.length === 1 ? "1 gap" : `${valid.length} gaps`;
  return {
    text: `${count}: ${formatClock(total)} missing`,
    lines: valid.map(
      (g) =>
        `at ${formatClock(g.at)}: ${formatClock(g.length)} missing from ` +
        new Date(g.unix).toLocaleTimeString(),
    ),
  };
}

/**
 * The IQ lengths offered for saving, limited to what the ring holds now. A ring that holds less
 * than the shortest step offers all it has.
 */
export function iqRingChoices(dumpableSeconds: number): number[] {
  const whole = Math.floor(dumpableSeconds);
  const steps = [10, 30, 60, 120].filter((s) => s <= whole);
  return steps.length === 0 && whole >= 1 ? [whole] : steps;
}

/** Seconds a full ring can save: the configured window, less when the memory cap cuts it. */
export function iqRingWindow(
  status: Pick<IqRingStatus, "seconds" | "capacityBytes" | "bytesPerSecond">,
): number {
  if (status.bytesPerSecond <= 0) return status.seconds;
  // The daemon hands out at most 80 % of the buffer.
  const fits = Math.floor((status.capacityBytes * 4) / 5 / status.bytesPerSecond);
  return Math.min(status.seconds, fits);
}

/** `4.8 MB/s`, `1.2 GB` etc. in one line: what the ring costs, for the settings hint. */
export function ringCost(status: Pick<IqRingStatus, "bytesPerSecond" | "capacityBytes">): string {
  const rate = status.bytesPerSecond > 0 ? `${formatBytes(status.bytesPerSecond)}/s` : "";
  const memory = formatBytes(status.capacityBytes);
  return rate === "" ? memory : `${memory} of memory, ${rate} of IQ`;
}

/** A run of clips that were saved together (shown under one header) or a single clip. */
export interface RecordingGroup {
  /** The `meta.group` id; null for a clip on its own. */
  group: string | null;
  items: Recording[];
}

/**
 * Cluster the clips of a group next to each other (at the place of the group's newest clip), so
 * "save all receivers" shows up as one block, whatever ids the clips got.
 */
export function groupRecordings(items: readonly Recording[]): RecordingGroup[] {
  const out: RecordingGroup[] = [];
  const byGroup = new Map<string, RecordingGroup>();
  for (const r of items) {
    if (r.group === null) {
      out.push({ group: null, items: [r] });
      continue;
    }
    const existing = byGroup.get(r.group);
    if (existing) {
      existing.items.push(r);
    } else {
      const created = { group: r.group, items: [r] };
      byGroup.set(r.group, created);
      out.push(created);
    }
  }
  return out;
}

/** One line of the library list: a header over a saved-together group, or a clip. */
export type ListRow =
  { type: "header"; group: string; count: number } | { type: "row"; rec: Recording };

/** The list with a header before every group of clips that were saved together. */
export function listRows(items: readonly Recording[]): ListRow[] {
  return groupRecordings(items).flatMap((g): ListRow[] => [
    ...(g.group === null
      ? []
      : [{ type: "header", group: g.group, count: g.items.length } satisfies ListRow]),
    ...g.items.map((rec) => ({ type: "row", rec }) satisfies ListRow),
  ]);
}
