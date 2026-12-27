// Polls the status document of one TETRA instance (cell, calls on the air, is tetra-rx / the ETSI
// codec there) while a panel shows it.
//   GET /api/v1/plugin-instances/{id}/status -> { status: { tool, codec, signal, cell, now, ... } }

import { useCallback, useEffect, useRef, useState } from "react";
import { apiFetch } from "../auth/session";
import { httpError, isRec, readJson } from "../spectrum/api";
import { clockOffset, narrowClock, type ClockSample, type ClockWindow } from "./clock";
import { EMPTY_STATUS, parseStatus, type TetraStatus } from "./model";

export const TETRA_POLL_MS = 1000;

/** A status document, with what the reply told about the server's clock. */
export type FetchedStatus = TetraStatus & { clock?: ClockSample };

export type FetchStatus = (instanceId: string, signal: AbortSignal) => Promise<FetchedStatus>;

export const fetchTetraStatus: FetchStatus = async (instanceId, signal) => {
  const sentAtMs = Date.now();
  const res = await apiFetch(`/api/v1/plugin-instances/${encodeURIComponent(instanceId)}/status`, {
    signal,
  });
  const body = await readJson(res);
  if (!res.ok) throw httpError(res, body);
  const date = Date.parse(res.headers.get("date") ?? "");
  const updated = isRec(body) ? body.updated_unix_ms : null;
  return {
    ...parseStatus(body),
    clock: {
      sentAtMs,
      receivedAtMs: Date.now(),
      dateMs: Number.isNaN(date) ? null : date,
      updatedMs: typeof updated === "number" && updated > 0 ? updated : null,
    },
  };
};

export interface TetraPoll {
  /** The last good document. */
  status: TetraStatus;
  /** The plugin could not be reached lately: do not claim a call is still going on. */
  stale: boolean;
  /** Server clock minus browser clock, in ms. */
  offsetMs: number;
  /** Server time of the last good poll; null before it. */
  asOfMs: number | null;
  /** Poll now, for example right after a control message. */
  refresh: () => void;
}

interface State {
  id: string | null;
  status: TetraStatus;
  stale: boolean;
  offsetMs: number;
  asOfMs: number | null;
}

const NOTHING: State = {
  id: null,
  status: EMPTY_STATUS,
  stale: false,
  offsetMs: 0,
  asOfMs: null,
};

/** The plugin's own picture of the channel, refreshed every second while the tab is visible. */
export function useTetraStatus(
  instanceId: string | null,
  fetchStatus: FetchStatus = fetchTetraStatus,
): TetraPoll {
  const [state, setState] = useState<State>(NOTHING);
  const pollNow = useRef<() => void>(() => {});
  const refresh = useCallback(() => pollNow.current(), []);
  useEffect(() => {
    if (instanceId === null) return;
    let cancelled = false;
    const abort = new AbortController();
    let busy = false;
    let clock: ClockWindow | null = null;
    const poll = async () => {
      if (busy || document.hidden) return;
      busy = true;
      try {
        const status = await fetchStatus(instanceId, abort.signal);
        if (status.clock !== undefined) clock = narrowClock(clock, status.clock);
        const offsetMs = clockOffset(clock);
        if (!cancelled) {
          setState({
            id: instanceId,
            status,
            stale: false,
            offsetMs,
            asOfMs: Date.now() + offsetMs,
          });
        }
      } catch {
        if (!cancelled) setState((s) => ({ ...s, id: instanceId, stale: true }));
      } finally {
        busy = false;
      }
    };
    pollNow.current = () => void poll();
    void poll();
    const timer = setInterval(() => void poll(), TETRA_POLL_MS);
    return () => {
      cancelled = true;
      abort.abort();
      clearInterval(timer);
      pollNow.current = () => {};
    };
  }, [instanceId, fetchStatus]);
  // A different instance than the one the last document belongs to starts from scratch.
  const current = instanceId === null || state.id !== instanceId ? NOTHING : state;
  return {
    status: current.status,
    stale: current.stale,
    offsetMs: current.offsetMs,
    asOfMs: current.asOfMs,
    refresh,
  };
}
