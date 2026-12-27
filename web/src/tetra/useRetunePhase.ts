// After a retune the decoder drops what it read from the old carrier and attributes anew. The
// status does not say so, so the short wait is concluded from the receiver's frequency.

import { useEffect, useState } from "react";
import type { TetraStatus } from "./model";

/** As in the decoder: less than half a carrier spacing is the same carrier. */
const CARRIER_TOLERANCE_HZ = 12_500;
/** The longest the wait is shown; a quiet or unreadable carrier says nothing new. */
export const RETUNE_WAIT_MS = 8000;
/** Readings this soon after a retune may still be from the old carrier or a clock error. */
const SETTLE_MS = 1500;

interface Retune {
  /** The carrier the history belongs to. */
  anchorHz: number | null;
  /** Server time of the pending retune; "new" until it is stamped, null when none is pending. */
  since: number | "new" | null;
}

/** True between a retune and the first thing read from the new carrier. */
export function useRetunePhase(
  tunedHz: number | null,
  status: TetraStatus,
  offsetMs: number,
): boolean {
  const [state, setState] = useState<Retune>({ anchorHz: tunedHz, since: null });
  if (tunedHz !== null) {
    if (state.anchorHz === null) {
      setState({ anchorHz: tunedHz, since: null });
    } else if (Math.abs(state.anchorHz - tunedHz) >= CARRIER_TOLERANCE_HZ) {
      setState({ anchorHz: tunedHz, since: "new" });
    }
  }
  const { since } = state;
  const read =
    typeof since === "number" &&
    (status.timeline.some((s) => s.fromMs > since + SETTLE_MS) ||
      status.slots.some((s) => s.lastSeenMs !== null && s.lastSeenMs > since + SETTLE_MS));
  if (read) setState({ anchorHz: state.anchorHz, since: null });
  useEffect(() => {
    if (since === null) return;
    // The clock is read outside rendering: first stamp the retune, then give up after the wait.
    const id = setTimeout(
      () =>
        setState((s) =>
          s.since === since ? { ...s, since: since === "new" ? Date.now() + offsetMs : null } : s,
        ),
      since === "new" ? 0 : RETUNE_WAIT_MS,
    );
    return () => clearTimeout(id);
  }, [since, offsetMs]);
  return since !== null && !read;
}
