// The status carries Unix times of the server; the timeline is drawn against the browser's clock.
// The offset between the two is narrowed down from every poll: the HTTP `Date` header names the
// server's second while the request was under way, and `updated_unix_ms` is a server time that
// has certainly passed.

export interface ClockSample {
  /** Browser clock when the request left and when the reply arrived. */
  sentAtMs: number;
  receivedAtMs: number;
  /** The reply's `Date` header (whole seconds); null without one. */
  dateMs: number | null;
  /** When the host last received the status document; null when not told. */
  updatedMs: number | null;
}

/** Bounds of `server clock - browser clock` in ms. */
export interface ClockWindow {
  lo: number;
  hi: number;
}

export function narrowClock(prev: ClockWindow | null, sample: ClockSample): ClockWindow | null {
  if (sample.dateMs === null || !Number.isFinite(sample.dateMs)) return prev;
  const lo = sample.dateMs - sample.receivedAtMs;
  const hi = sample.dateMs + 1000 - sample.sentAtMs;
  const updated = sample.updatedMs === null ? null : sample.updatedMs - sample.receivedAtMs;
  const floor = updated !== null && updated > lo && updated <= hi ? updated : lo;
  if (prev !== null && Math.max(prev.lo, floor) <= Math.min(prev.hi, hi)) {
    return { lo: Math.max(prev.lo, floor), hi: Math.min(prev.hi, hi) };
  }
  // No overlap with what was known: one of the clocks was set.
  return { lo: floor, hi };
}

/** What to add to the browser clock to get the server's. */
export const clockOffset = (window: ClockWindow | null): number =>
  window === null ? 0 : Math.round((window.lo + window.hi) / 2);
