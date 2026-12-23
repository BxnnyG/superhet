// "Seen before" for a vessel: what the decoder history knows about it, a local query
// (`GET /api/v1/ais/history?mmsi=`, ADR-0039). The panel waits a moment after a selection so
// clicking through the list does not fire a request per row, and keeps answers for a while.

import { useEffect, useSyncExternalStore } from "react";
import { Loader, type Load } from "../adsb/useExtras";
import { apiFetch } from "../auth/session";
import { ApiError, httpError, readJson } from "../spectrum/api";

export type { Load };

export interface SeenName {
  name: string;
  events: number;
  lastMs: number;
}

/** What the decoder history knows about a vessel. */
export interface SeenHistory {
  events: number;
  /** Distinct days (UTC) with a history event. */
  days: number;
  firstMs: number;
  lastMs: number;
  names: SeenName[];
}

const isRec = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);

/** Parse the reply: null when the vessel was never recorded. */
export function parseHistory(raw: unknown): SeenHistory | null {
  if (!isRec(raw) || raw.seen !== true) return null;
  const events = num(raw.events);
  const firstMs = num(raw.first_ms);
  const lastMs = num(raw.last_ms);
  if (events === null || firstMs === null || lastMs === null) return null;
  const names: SeenName[] = [];
  if (Array.isArray(raw.names)) {
    for (const n of raw.names) {
      if (!isRec(n)) continue;
      const name = str(n.name);
      const count = num(n.events);
      const last = num(n.last_ms);
      if (name !== null && count !== null && last !== null) {
        names.push({ name, events: count, lastMs: last });
      }
    }
  }
  return { events, days: num(raw.days) ?? 1, firstMs, lastMs, names };
}

export interface AisApi {
  /** When the decoder history first and last heard the vessel; null if never. */
  history(mmsi: number, signal?: AbortSignal): Promise<SeenHistory | null>;
}

export function createAisApi(fetchImpl: typeof fetch = apiFetch): AisApi {
  return {
    async history(mmsi, signal) {
      let res: Response;
      try {
        res = await fetchImpl(`/api/v1/ais/history?mmsi=${mmsi}`, { signal });
      } catch (e) {
        if (e instanceof DOMException && e.name === "AbortError") throw e;
        throw new ApiError(e instanceof Error ? e.message : "network error");
      }
      const parsed = await readJson(res);
      if (!res.ok) throw httpError(res, parsed);
      return parseHistory(parsed);
    },
  };
}

const defaultApi = createAisApi();
const loaders = new WeakMap<AisApi, Loader<SeenHistory | null>>();

function loaderOf(api: AisApi): Loader<SeenHistory | null> {
  let l = loaders.get(api);
  if (l === undefined) {
    l = new Loader<SeenHistory | null>();
    loaders.set(api, l);
  }
  return l;
}

/** What the decoder history says about one vessel. */
export function useVesselHistory(mmsi: number, api: AisApi = defaultApi): Load<SeenHistory | null> {
  const loader = loaderOf(api);
  const key = String(mmsi);
  const load = useSyncExternalStore(loader.subscribe, () => loader.snapshot(key));
  useEffect(
    () => loader.request(key, (signal) => api.history(mmsi, signal)),
    [loader, key, api, mmsi],
  );
  return load;
}
