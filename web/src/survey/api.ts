// Band survey (docs/band-survey.md, ADR-0036): admin API client and parsers.
//
//   GET    /api/v1/admin/survey/{dev}                 -> settings, daemon status, channel count
//   PUT    /api/v1/admin/survey/{dev}/settings        -> settings
//   POST   /api/v1/admin/survey/{dev}/start|stop      -> status, settings
//   GET    /api/v1/admin/survey/{dev}/channels        -> { total, channels }
//   GET    /api/v1/admin/survey/{dev}/channels/{id}   -> { channel }
//   GET    /api/v1/admin/survey/{dev}/hops            -> { hops }
//   GET    /api/v1/admin/survey/{dev}/heatmap         -> { cell_hz, cells }
//   GET    /api/v1/admin/survey/{dev}/changes?since_ms= -> { new, silent }
//   GET    /api/v1/admin/survey/{dev}/export?format=  -> CSV / JSON / JSON Lines download
//   DELETE /api/v1/admin/survey/{dev}/data            -> forget everything

import { apiFetch } from "../auth/session";
import { isJson, request, type FetchLike, type Json } from "../http";

export type Phase = "discovery" | "watch";
export type RunState = "running" | "waiting" | "off";

export interface SurveyRange {
  startHz: number;
  endHz: number;
  label: string;
  /** Long-dwell seconds for hops touching this range; null = the default. */
  watchDwellS: number | null;
}

/** One weekly window; `days` has bit 0 = Monday ... bit 6 = Sunday, times are minutes after local midnight. */
export interface ScheduleWindow {
  days: number;
  startMin: number;
  endMin: number;
}

export type Schedule =
  | { kind: "continuous" }
  | { kind: "manual" }
  | {
      kind: "nightly";
      startHour: number;
      endHour: number;
      utcOffsetMin: number;
      /** IANA zone the hours are local to; the server follows its daylight saving time. */
      timeZone?: string;
    }
  | { kind: "windows"; windows: ScheduleWindow[]; utcOffsetMin: number; timeZone?: string };

export interface SurveyConfig {
  ranges: SurveyRange[];
  exclusions: SurveyRange[];
  sampleRate: number;
  discoveryDwellMs: number;
  watchDwellS: number;
  thresholdDb: number;
  minHits: number;
  mode: "idle" | "dedicated";
  resumeAfterS: number;
  activityBoost: number;
  reportEveryS: number;
  /** Confirm protocols with short decoder probes. */
  probes: boolean;
}

export interface SurveySettings {
  enabled: boolean;
  schedule: Schedule;
  config: SurveyConfig;
  /** Set by the server: a Start outside the schedule runs until then (unix seconds). */
  overrideUntil?: number;
}

export interface SurveyHopNow {
  index: number;
  centerHz: number;
  loHz: number;
  hiHz: number;
  dwellS: number;
  elapsedS: number;
}

/** A decoder probe in flight (identity and counts only, never content). */
export interface SurveyProbeNow {
  freqHz: number;
  tool: string;
  elapsedS: number;
}

/** How far the current pass (the discovery sweep or one watch round) is. */
export interface SurveyPass {
  kind: Phase;
  /** Watch round number (1 = first); 0 while discovering. */
  number: number;
  done: number;
  total: number;
  remainingS: number;
  /** Expected finish, unix ms; null while the survey waits for the device. */
  etaMs: number | null;
  /** Start of this watch round and of the one before it, unix ms. */
  startedMs: number | null;
  previousStartedMs: number | null;
}

export interface SurveyStatus {
  state: RunState;
  phase: Phase;
  hops: number;
  discoveryDone: number;
  discoveryEstimateS: number;
  cycleEstimateS: number;
  watchDwellS: number;
  startedMs: number | null;
  mode: "idle" | "dedicated";
  /** Why a waiting survey waits (`viewers`, `decoder`, `locked`, `cooldown`, `user`, ...). */
  waitingFor: string;
  hop: SurveyHopNow | null;
  probe: SurveyProbeNow | null;
  pass: SurveyPass | null;
}

export interface SurveyOverview {
  device: string;
  settings: SurveySettings;
  saved: boolean;
  /** Null when the daemon does not answer. */
  status: SurveyStatus | null;
  channels: number;
}

export interface Evidence {
  kind: string;
  detail: string;
  weight: number;
}

export interface Suggest {
  mode: string | null;
  bandwidthHz: number | null;
  pluginId: string | null;
}

export interface SurveyChannel {
  id: number;
  freqHz: number;
  bandwidthHz: number;
  firstSeenMs: number;
  lastSeenMs: number;
  observations: number;
  occupancy: number;
  observedS: number;
  activeS: number;
  peakDb: number;
  medianDb: number | null;
  cls: string;
  label: string;
  confidence: number;
  /** A decoder probe confirmed the protocol. */
  confirmed: boolean;
  suggest: Suggest;
  // Detail only.
  evidence: Evidence[];
  alternatives: Array<{ cls: string; confidence: number }>;
  byHour: Array<number | null>;
  byWeekday: Array<number | null>;
  probe: { synced: boolean; detail: string } | null;
}

export interface SurveyHop {
  centerHz: number;
  loHz: number;
  hiHz: number;
  discoveryS: number;
  watchedS: number;
  passes: number;
  detections: number;
  lastObservedMs: number | null;
  lastWatchedMs: number | null;
}

export interface HeatCell {
  hourMs: number;
  cell: number;
  share: number;
  maxDb: number;
}

export interface Heatmap {
  cellHz: number;
  fromHz: number;
  toHz: number;
  cells: HeatCell[];
}

export interface ChannelQuery {
  minHz?: number;
  maxHz?: number;
  classes?: string[];
  minConfidence?: number;
  minOccupancy?: number;
  seenWithinS?: number;
  confirmed?: boolean;
  q?: string;
  sort?: "freq" | "last_seen" | "occupancy" | "level" | "confidence";
  desc?: boolean;
  limit?: number;
  offset?: number;
}

/** What changed since a point in time. */
export interface SurveyChanges {
  sinceMs: number;
  nowMs: number;
  /** First seen after `sinceMs`. */
  added: SurveyChannel[];
  /** Not seen since before `sinceMs` although their hop was watched afterwards. */
  silent: SurveyChannel[];
}

export type ExportFormat = "csv" | "json" | "jsonl";

export interface SurveyApi {
  overview(device: string, signal?: AbortSignal): Promise<SurveyOverview>;
  saveSettings(device: string, settings: SurveySettings): Promise<SurveySettings>;
  start(device: string): Promise<{ status: SurveyStatus | null; settings: SurveySettings }>;
  stop(device: string): Promise<{ status: SurveyStatus | null; settings: SurveySettings }>;
  channels(
    device: string,
    query: ChannelQuery,
    signal?: AbortSignal,
  ): Promise<{ total: number; channels: SurveyChannel[] }>;
  channel(device: string, id: number): Promise<SurveyChannel>;
  removeChannel(device: string, id: number): Promise<void>;
  hops(device: string, signal?: AbortSignal): Promise<SurveyHop[]>;
  heatmap(
    device: string,
    fromHz: number,
    toHz: number,
    hours: number,
    signal?: AbortSignal,
  ): Promise<Heatmap>;
  changes(device: string, sinceMs: number, signal?: AbortSignal): Promise<SurveyChanges>;
  clear(device: string): Promise<void>;
  /** URL that downloads the (filtered) channel list. */
  exportUrl(device: string, format: ExportFormat, query: ChannelQuery): string;
}

const str = (v: unknown, d = ""): string => (typeof v === "string" ? v : d);
const num = (v: unknown, d = 0): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
const numOrNull = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;
const list = (v: unknown): Json[] => (Array.isArray(v) ? v.filter(isJson) : []);

function parseRange(raw: Json): SurveyRange {
  return {
    startHz: num(raw.start_hz),
    endHz: num(raw.end_hz),
    label: str(raw.label),
    watchDwellS: numOrNull(raw.watch_dwell_s),
  };
}

function rangeBody(r: SurveyRange): Json {
  const body: Json = { start_hz: r.startHz, end_hz: r.endHz };
  if (r.label !== "") body.label = r.label;
  if (r.watchDwellS !== null) body.watch_dwell_s = r.watchDwellS;
  return body;
}

export function parseSettings(raw: unknown): SurveySettings {
  const o = isJson(raw) ? raw : {};
  const c = isJson(o.config) ? o.config : {};
  const s = isJson(o.schedule) ? o.schedule : {};
  const zone = typeof s.time_zone === "string" ? { timeZone: s.time_zone } : {};
  const schedule: Schedule =
    s.kind === "nightly"
      ? {
          kind: "nightly",
          startHour: num(s.start_hour, 22),
          endHour: num(s.end_hour, 6),
          utcOffsetMin: num(s.utc_offset_min),
          ...zone,
        }
      : s.kind === "windows"
        ? {
            kind: "windows",
            windows: list(s.windows).map((w) => ({
              days: num(w.days, 127),
              startMin: num(w.start_min),
              endMin: num(w.end_min),
            })),
            utcOffsetMin: num(s.utc_offset_min),
            ...zone,
          }
        : s.kind === "manual"
          ? { kind: "manual" }
          : { kind: "continuous" };
  return {
    enabled: o.enabled === true,
    schedule,
    ...(typeof o.override_until === "number" ? { overrideUntil: o.override_until } : {}),
    config: {
      ranges: list(c.ranges).map(parseRange),
      exclusions: list(c.exclusions).map(parseRange),
      sampleRate: num(c.sample_rate, 2_400_000),
      discoveryDwellMs: num(c.discovery_dwell_ms, 2000),
      watchDwellS: num(c.watch_dwell_s, 180),
      thresholdDb: num(c.threshold_db, 8),
      minHits: num(c.min_hits, 2),
      mode: c.mode === "dedicated" ? "dedicated" : "idle",
      resumeAfterS: num(c.resume_after_s, 120),
      activityBoost: num(c.activity_boost, 3),
      reportEveryS: num(c.report_every_s, 60),
      probes: c.probes !== false,
    },
  };
}

export function settingsBody(s: SurveySettings): Json {
  const schedule: Json =
    s.schedule.kind === "nightly"
      ? {
          kind: "nightly",
          start_hour: s.schedule.startHour,
          end_hour: s.schedule.endHour,
          utc_offset_min: s.schedule.utcOffsetMin,
          time_zone: s.schedule.timeZone,
        }
      : s.schedule.kind === "windows"
        ? {
            kind: "windows",
            windows: s.schedule.windows.map((w) => ({
              days: w.days,
              start_min: w.startMin,
              end_min: w.endMin,
            })),
            utc_offset_min: s.schedule.utcOffsetMin,
            time_zone: s.schedule.timeZone,
          }
        : { kind: s.schedule.kind };
  const c = s.config;
  return {
    enabled: s.enabled,
    schedule,
    config: {
      ranges: c.ranges.map(rangeBody),
      exclusions: c.exclusions.map(rangeBody),
      sample_rate: c.sampleRate,
      discovery_dwell_ms: c.discoveryDwellMs,
      watch_dwell_s: c.watchDwellS,
      threshold_db: c.thresholdDb,
      min_hits: c.minHits,
      mode: c.mode,
      resume_after_s: c.resumeAfterS,
      activity_boost: c.activityBoost,
      report_every_s: c.reportEveryS,
      probes: c.probes,
    },
  };
}

export function parseStatus(raw: unknown): SurveyStatus | null {
  if (!isJson(raw)) return null;
  const state: RunState = raw.state === "running" || raw.state === "waiting" ? raw.state : "off";
  const hop = isJson(raw.hop)
    ? {
        index: num(raw.hop.index),
        centerHz: num(raw.hop.center_hz),
        loHz: num(raw.hop.lo_hz),
        hiHz: num(raw.hop.hi_hz),
        dwellS: num(raw.hop.dwell_s),
        elapsedS: num(raw.hop.elapsed_s),
      }
    : null;
  return {
    state,
    phase: raw.phase === "watch" ? "watch" : "discovery",
    hops: num(raw.hops),
    discoveryDone: num(raw.discovery_done),
    discoveryEstimateS: num(raw.discovery_estimate_s),
    cycleEstimateS: num(raw.cycle_estimate_s),
    watchDwellS: num(raw.watch_dwell_s),
    startedMs: numOrNull(raw.started_ms),
    mode: raw.mode === "dedicated" ? "dedicated" : "idle",
    waitingFor: str(raw.waiting_for),
    probe: isJson(raw.probe)
      ? {
          freqHz: num(raw.probe.freq_hz),
          tool: str(raw.probe.tool),
          elapsedS: num(raw.probe.elapsed_s),
        }
      : null,
    hop,
    pass: isJson(raw.pass)
      ? {
          kind: raw.pass.kind === "watch" ? "watch" : "discovery",
          number: num(raw.pass.number),
          done: num(raw.pass.done),
          total: num(raw.pass.total),
          remainingS: num(raw.pass.remaining_s),
          etaMs: numOrNull(raw.pass.eta_ms),
          startedMs: numOrNull(raw.pass.started_ms),
          previousStartedMs: numOrNull(raw.pass.previous_started_ms),
        }
      : null,
  };
}

function ratios(v: unknown): Array<number | null> {
  return Array.isArray(v) ? v.map(numOrNull) : [];
}

export function parseChannel(raw: Json): SurveyChannel {
  const s = isJson(raw.suggest) ? raw.suggest : {};
  const p = isJson(raw.probe) ? raw.probe : null;
  return {
    id: num(raw.id),
    freqHz: num(raw.freq_hz),
    bandwidthHz: num(raw.bandwidth_hz),
    firstSeenMs: num(raw.first_seen_ms),
    lastSeenMs: num(raw.last_seen_ms),
    observations: num(raw.observations),
    occupancy: num(raw.occupancy),
    observedS: num(raw.observed_s),
    activeS: num(raw.active_s),
    peakDb: num(raw.peak_db),
    medianDb: numOrNull(raw.median_db),
    cls: str(raw.class),
    label: str(raw.label),
    confidence: num(raw.confidence),
    confirmed: raw.confirmed === true,
    suggest: {
      mode: typeof s.mode === "string" ? s.mode : null,
      bandwidthHz: numOrNull(s.bandwidth_hz),
      pluginId: typeof s.plugin_id === "string" ? s.plugin_id : null,
    },
    evidence: list(raw.evidence).map((e) => ({
      kind: str(e.kind),
      detail: str(e.detail),
      weight: num(e.weight),
    })),
    alternatives: (Array.isArray(raw.alternatives) ? raw.alternatives : [])
      .filter((a): a is [string, number] => Array.isArray(a) && typeof a[0] === "string")
      .map((a) => ({ cls: a[0], confidence: num(a[1]) })),
    byHour: ratios(raw.occupancy_by_hour),
    byWeekday: ratios(raw.occupancy_by_weekday),
    probe: p ? { synced: p.synced === true, detail: str(p.detail) } : null,
  };
}

function parseHop(raw: Json): SurveyHop {
  return {
    centerHz: num(raw.center_hz),
    loHz: num(raw.lo_hz),
    hiHz: num(raw.hi_hz),
    discoveryS: num(raw.discovery_s),
    watchedS: num(raw.watched_s),
    passes: num(raw.passes),
    detections: num(raw.detections),
    lastObservedMs: numOrNull(raw.last_observed_ms),
    lastWatchedMs: numOrNull(raw.last_watched_ms),
  };
}

export function queryString(q: ChannelQuery): string {
  const p = new URLSearchParams();
  if (q.minHz !== undefined) p.set("min_hz", String(Math.round(q.minHz)));
  if (q.maxHz !== undefined) p.set("max_hz", String(Math.round(q.maxHz)));
  if (q.classes && q.classes.length > 0) p.set("class", q.classes.join(","));
  if (q.minConfidence !== undefined) p.set("min_confidence", String(q.minConfidence));
  if (q.minOccupancy !== undefined) p.set("min_occupancy", String(q.minOccupancy));
  if (q.seenWithinS !== undefined) p.set("seen_within_s", String(Math.round(q.seenWithinS)));
  if (q.confirmed !== undefined) p.set("confirmed", String(q.confirmed));
  if (q.q) p.set("q", q.q);
  if (q.sort) p.set("sort", q.sort);
  if (q.desc) p.set("order", "desc");
  if (q.limit !== undefined) p.set("limit", String(q.limit));
  if (q.offset !== undefined) p.set("offset", String(q.offset));
  const text = p.toString();
  return text === "" ? "" : `?${text}`;
}

export function createSurveyApi(fetchImpl: FetchLike = apiFetch): SurveyApi {
  const base = (device: string) => `/api/v1/admin/survey/${encodeURIComponent(device)}`;
  const get = (url: string, signal?: AbortSignal) => request("GET", url, { signal, fetchImpl });
  const switchTo = async (device: string, action: "start" | "stop") => {
    const r = await request("POST", `${base(device)}/${action}`, { fetchImpl });
    const b = isJson(r.body) ? r.body : {};
    return { status: parseStatus(b.status), settings: parseSettings(b.settings) };
  };
  return {
    async overview(device, signal) {
      const r = await get(base(device), signal);
      const b = isJson(r.body) ? r.body : {};
      return {
        device: str(b.device, device),
        settings: parseSettings(b.settings),
        saved: b.saved === true,
        status: parseStatus(b.status),
        channels: num(b.channels),
      };
    },
    async saveSettings(device, settings) {
      const r = await request("PUT", `${base(device)}/settings`, {
        body: settingsBody(settings),
        fetchImpl,
      });
      return parseSettings(isJson(r.body) ? r.body.settings : null);
    },
    start: (device) => switchTo(device, "start"),
    stop: (device) => switchTo(device, "stop"),
    async channels(device, query, signal) {
      const r = await get(`${base(device)}/channels${queryString(query)}`, signal);
      const b = isJson(r.body) ? r.body : {};
      return { total: num(b.total), channels: list(b.channels).map(parseChannel) };
    },
    async channel(device, id) {
      const r = await get(`${base(device)}/channels/${id}`);
      return parseChannel(isJson(r.body) && isJson(r.body.channel) ? r.body.channel : {});
    },
    async removeChannel(device, id) {
      await request("DELETE", `${base(device)}/channels/${id}`, { fetchImpl });
    },
    async hops(device, signal) {
      const r = await get(`${base(device)}/hops`, signal);
      return list(isJson(r.body) ? r.body.hops : []).map(parseHop);
    },
    async heatmap(device, fromHz, toHz, hours, signal) {
      const q = `?from_hz=${Math.round(fromHz)}&to_hz=${Math.round(toHz)}&hours=${hours}`;
      const r = await get(`${base(device)}/heatmap${q}`, signal);
      const b = isJson(r.body) ? r.body : {};
      return {
        cellHz: num(b.cell_hz, 25_000),
        fromHz: num(b.from_hz, fromHz),
        toHz: num(b.to_hz, toHz),
        cells: list(b.cells).map((c) => ({
          hourMs: num(c.hour_ms),
          cell: num(c.cell),
          share: num(c.share),
          maxDb: num(c.max_db),
        })),
      };
    },
    async changes(device, sinceMs, signal) {
      const r = await get(`${base(device)}/changes?since_ms=${Math.round(sinceMs)}`, signal);
      const b = isJson(r.body) ? r.body : {};
      return {
        sinceMs: num(b.since_ms, sinceMs),
        nowMs: num(b.now_ms),
        added: list(b.new).map(parseChannel),
        silent: list(b.silent).map(parseChannel),
      };
    },
    async clear(device) {
      await request("DELETE", `${base(device)}/data`, { fetchImpl });
    },
    exportUrl(device, format, query) {
      const q = queryString({ ...query, limit: undefined, offset: undefined });
      return `${base(device)}/export${q === "" ? "?" : `${q}&`}format=${format}`;
    },
  };
}
