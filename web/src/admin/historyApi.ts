// Typed client for the admin decoder history (docs/api-decoder-history.md, ADR-0035):
//   GET /api/v1/admin/decoder-history            -> one page of events (keyset cursor)
//   GET /api/v1/admin/decoder-history/overview   -> rows, span, storage, who produced what
//   GET /api/v1/admin/decoder-history/stats      -> totals per plugin and day for a filter
//   GET /api/v1/admin/decoder-history/export.csv | export.jsonl -> streamed downloads

import { isJson, request, type FetchLike, type Json } from "../http";

export type HistoryOrder = "newest" | "oldest";

/** The filter of the history page, in the units of the API. */
export interface HistoryFilter {
  fromMs?: number;
  toMs?: number;
  /** Plugin id or `core`. */
  source?: string;
  /** Event type (`pocsag.message`, `dtmf`, ...). */
  kind?: string;
  device?: string;
  vfo?: number;
  freqMinHz?: number;
  freqMaxHz?: number;
  /** Substring of the message. */
  text?: string;
  /** Address, callsign, ICAO, MMSI ... (exact). */
  identifier?: string;
  order?: HistoryOrder;
}

export interface HistoryEvent {
  id: number;
  tsMs: number;
  device: string;
  vfo: number | null;
  freqHz: number | null;
  mode: string | null;
  kind: string;
  source: string;
  value: string;
  /** The stored JSON as the plugin reported it (`instance`, `ts`, `data`). */
  meta: unknown;
}

export interface HistoryPage {
  events: HistoryEvent[];
  nextCursor: string | null;
}

export interface Count {
  name: string;
  count: number;
}

export interface HistoryOverview {
  rows: number;
  oldestMs: number | null;
  newestMs: number | null;
  storageBytes: number;
  sources: Count[];
  devices: Count[];
  kinds: Count[];
  /** What the worker prunes by; null before its first start. */
  retention: { days: number; maxRows: number; env: string } | null;
}

export interface HistoryStats {
  total: number;
  bySource: { source: string; count: number; firstMs: number; lastMs: number }[];
  byDay: { day: string; source: string; count: number }[];
}

export type CsvFlavour = "standard" | "excel" | "excel-de";

export interface HistoryApi {
  page(
    filter: HistoryFilter,
    opts: { limit: number; cursor?: string },
    signal?: AbortSignal,
  ): Promise<HistoryPage>;
  overview(signal?: AbortSignal): Promise<HistoryOverview>;
  stats(filter: HistoryFilter, signal?: AbortSignal): Promise<HistoryStats>;
  /** Download URL of the current filter (the session cookie rides along). */
  exportUrl(filter: HistoryFilter, format: "csv" | "jsonl", flavour?: CsvFlavour): string;
}

const BASE = "/api/v1/admin/decoder-history";

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

/** The query string of a filter (no paging, no leading `?`). */
export function filterQuery(f: HistoryFilter): URLSearchParams {
  const q = new URLSearchParams();
  const set = (k: string, v: string | number | undefined) => {
    if (v !== undefined && v !== "") q.set(k, String(v));
  };
  set("from", f.fromMs);
  set("to", f.toMs);
  set("source", f.source);
  set("kind", f.kind);
  set("dev", f.device);
  set("vfo", f.vfo);
  set("freq_min", f.freqMinHz);
  set("freq_max", f.freqMaxHz);
  set("q", f.text);
  set("id", f.identifier);
  set("order", f.order);
  return q;
}

export function parseEvent(raw: unknown): HistoryEvent | null {
  if (!isJson(raw)) return null;
  const id = num(raw.id);
  const tsMs = num(raw.ts_ms);
  const device = str(raw.device);
  const kind = str(raw.kind);
  const source = str(raw.source);
  if (id === null || tsMs === null || device === null || kind === null || source === null) {
    return null;
  }
  return {
    id,
    tsMs,
    device,
    vfo: num(raw.vfo),
    freqHz: num(raw.freq_hz),
    mode: str(raw.mode),
    kind,
    source,
    value: str(raw.value) ?? "",
    meta: raw.meta ?? null,
  };
}

export function parsePage(raw: unknown): HistoryPage {
  if (!isJson(raw) || !Array.isArray(raw.events)) throw new Error("Unexpected history reply.");
  const events: HistoryEvent[] = [];
  for (const e of raw.events) {
    const parsed = parseEvent(e);
    if (parsed !== null) events.push(parsed);
  }
  return { events, nextCursor: str(raw.next_cursor) };
}

function counts(raw: unknown, key: string): Count[] {
  if (!Array.isArray(raw)) return [];
  const out: Count[] = [];
  for (const row of raw) {
    if (!isJson(row)) continue;
    const name = str(row[key]);
    const count = num(row.count);
    if (name !== null && count !== null) out.push({ name, count });
  }
  return out;
}

export function parseOverview(raw: unknown): HistoryOverview {
  if (!isJson(raw)) throw new Error("Unexpected history overview.");
  const r: Json = isJson(raw.retention) ? raw.retention : {};
  const days = num(r.days);
  return {
    rows: num(raw.rows) ?? 0,
    oldestMs: num(raw.oldest_ms),
    newestMs: num(raw.newest_ms),
    storageBytes: num(raw.storage_bytes) ?? 0,
    sources: counts(raw.sources, "source"),
    devices: counts(raw.devices, "device"),
    kinds: counts(raw.kinds, "kind"),
    retention:
      days === null
        ? null
        : {
            days,
            maxRows: num(r.max_rows) ?? 0,
            env: str(r.env) ?? "SUPERHET_EVENT_RETENTION_DAYS",
          },
  };
}

export function parseStats(raw: unknown): HistoryStats {
  if (!isJson(raw)) throw new Error("Unexpected history totals.");
  const bySource: HistoryStats["bySource"] = [];
  for (const row of Array.isArray(raw.by_source) ? raw.by_source : []) {
    if (!isJson(row)) continue;
    const source = str(row.source);
    const count = num(row.count);
    if (source === null || count === null) continue;
    bySource.push({
      source,
      count,
      firstMs: num(row.first_ms) ?? 0,
      lastMs: num(row.last_ms) ?? 0,
    });
  }
  const byDay: HistoryStats["byDay"] = [];
  for (const row of Array.isArray(raw.by_day) ? raw.by_day : []) {
    if (!isJson(row)) continue;
    const day = str(row.day);
    const source = str(row.source);
    const count = num(row.count);
    if (day !== null && source !== null && count !== null) byDay.push({ day, source, count });
  }
  return { total: num(raw.total) ?? 0, bySource, byDay };
}

export function createHistoryApi(fetchImpl?: FetchLike): HistoryApi {
  const get = (url: string, signal?: AbortSignal) =>
    request("GET", url, { signal, fetchImpl }).then((r) => r.body);
  return {
    async page(filter, { limit, cursor }, signal) {
      const q = filterQuery(filter);
      q.set("limit", String(limit));
      if (cursor !== undefined) q.set("cursor", cursor);
      return parsePage(await get(`${BASE}?${q.toString()}`, signal));
    },
    async overview(signal) {
      return parseOverview(await get(`${BASE}/overview`, signal));
    },
    async stats(filter, signal) {
      return parseStats(await get(`${BASE}/stats?${filterQuery(filter).toString()}`, signal));
    },
    exportUrl(filter, format, flavour = "standard") {
      const q = filterQuery(filter);
      if (format === "csv" && flavour !== "standard") q.set("bom", "1");
      if (format === "csv" && flavour === "excel-de") q.set("delimiter", "semicolon");
      const query = q.toString();
      return `${BASE}/export.${format}${query === "" ? "" : `?${query}`}`;
    },
  };
}
