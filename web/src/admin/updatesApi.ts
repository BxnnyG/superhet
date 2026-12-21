// Version, update check and update hand-over (docs/updates.md, ADR-0037).

import { apiFetch } from "../auth/session";
import { isJson, request, type FetchLike, type Json } from "../http";

export interface ReleaseNote {
  tag: string;
  version: string;
  name: string;
  prerelease: boolean;
  publishedAt: string;
  /** Release notes, Markdown-lite (render with `MarkdownLite`, never as HTML). */
  body: string;
}

export type UpdateChannel = "auto" | "stable" | "prerelease";

export interface UpdaterInfo {
  configured: boolean;
  reachable: boolean;
  /** Why it cannot be used ("" when it can). */
  error: string;
  /** A job is running right now. */
  busy: boolean;
}

export interface UpdatesInfo {
  build: {
    version: string;
    gitSha: string;
    buildDate: string;
    kind: "release" | "edge" | "dev";
    releaseUrl: string;
  };
  check: {
    enabled: boolean;
    /** SUPERHET_UPDATE_CHECK fixes the switch. */
    locked: boolean;
    /** The channel in force (auto resolved). */
    channel: "stable" | "prerelease";
    configuredChannel: UpdateChannel;
    lastAttemptMs: number | null;
    lastSuccessMs: number | null;
    lastError: string;
    nextRunMs: number | null;
    source: string;
  };
  updateAvailable: boolean;
  latest: string | null;
  /** Releases newer than this build, newest first. */
  newer: ReleaseNote[];
  /** Shell commands for a manual update to `latest`. */
  commands: string[];
  updater: UpdaterInfo;
}

export type JobState = "running" | "succeeded" | "failed";

export interface UpdateJob {
  id: number;
  version: string;
  state: JobState;
  /** check, download, pull, apply or done. */
  step: string;
  startedMs: number;
  finishedMs: number | null;
  message: string;
  lines: string[];
}

export interface UpdatesApi {
  get(signal?: AbortSignal): Promise<UpdatesInfo>;
  saveSettings(patch: { enabled?: boolean; channel?: UpdateChannel }): Promise<UpdatesInfo>;
  checkNow(): Promise<UpdatesInfo>;
  /** Back up, then hand the update to the updater. Rejects with code `backup_failed` when the
   *  backup did not work and `skipBackup` was not set. */
  apply(version: string, skipBackup: boolean): Promise<UpdateJob | null>;
  job(signal?: AbortSignal): Promise<UpdateJob | null>;
  /** The version the api reports now; null when it does not answer (restarting). */
  publicVersion(signal?: AbortSignal): Promise<string | null>;
}

const str = (v: unknown, d = ""): string => (typeof v === "string" ? v : d);
const num = (v: unknown, d = 0): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
const optNum = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;
const list = (v: unknown): Json[] => (Array.isArray(v) ? v.filter(isJson) : []);

function parseRelease(r: Json): ReleaseNote {
  return {
    tag: str(r.tag),
    version: str(r.version),
    name: str(r.name),
    prerelease: r.prerelease === true,
    publishedAt: str(r.published_at),
    body: str(r.body),
  };
}

export function parseUpdates(raw: unknown): UpdatesInfo {
  const o = isJson(raw) ? raw : {};
  const b = isJson(o.build) ? o.build : {};
  const c = isJson(o.check) ? o.check : {};
  const u = isJson(o.updater) ? o.updater : {};
  const status = isJson(u.status) ? u.status : {};
  const kind = str(b.kind);
  const configured = str(c.configured_channel);
  return {
    build: {
      version: str(b.version, "unknown"),
      gitSha: str(b.git_sha, "unknown"),
      buildDate: str(b.build_date, "unknown"),
      kind: kind === "release" || kind === "edge" ? kind : "dev",
      releaseUrl: str(b.release_url),
    },
    check: {
      enabled: c.enabled === true,
      locked: c.locked === true,
      channel: c.channel === "stable" ? "stable" : "prerelease",
      configuredChannel:
        configured === "stable" || configured === "prerelease" ? configured : "auto",
      lastAttemptMs: optNum(c.last_attempt_ms),
      lastSuccessMs: optNum(c.last_success_ms),
      lastError: str(c.last_error),
      nextRunMs: optNum(c.next_run_ms),
      source: str(c.source, "api.github.com"),
    },
    updateAvailable: o.update_available === true,
    latest: typeof o.latest === "string" ? o.latest : null,
    newer: list(o.newer).map(parseRelease),
    commands: Array.isArray(o.commands) ? o.commands.filter((x) => typeof x === "string") : [],
    updater: {
      configured: u.configured === true,
      reachable: u.reachable === true,
      error: str(u.error),
      busy: isJson(status.job) && status.job.state === "running",
    },
  };
}

export function parseJob(raw: unknown): UpdateJob | null {
  const j = isJson(raw) && "job" in raw ? raw.job : raw;
  if (!isJson(j)) return null;
  const state = str(j.state);
  return {
    id: num(j.id),
    version: str(j.version),
    state: state === "succeeded" || state === "failed" ? state : "running",
    step: str(j.step),
    startedMs: num(j.started_ms),
    finishedMs: optNum(j.finished_ms),
    message: str(j.message),
    lines: Array.isArray(j.lines) ? j.lines.filter((x) => typeof x === "string") : [],
  };
}

export function createUpdatesApi(fetchImpl: FetchLike = apiFetch): UpdatesApi {
  return {
    async get(signal) {
      const reply = await request("GET", "/api/v1/admin/updates", { signal, fetchImpl });
      return parseUpdates(reply.body);
    },
    async saveSettings(patch) {
      const reply = await request("PUT", "/api/v1/admin/updates/settings", {
        body: patch,
        fetchImpl,
      });
      return parseUpdates(reply.body);
    },
    async checkNow() {
      const reply = await request("POST", "/api/v1/admin/updates/check", { fetchImpl });
      return parseUpdates(reply.body);
    },
    async apply(version, skipBackup) {
      const reply = await request("POST", "/api/v1/admin/updates/apply", {
        body: { version, skip_backup: skipBackup },
        fetchImpl,
      });
      return parseJob(reply.body);
    },
    async job(signal) {
      const reply = await request("GET", "/api/v1/admin/updates/job", { signal, fetchImpl });
      return parseJob(reply.body);
    },
    async publicVersion(signal) {
      try {
        const res = await fetchImpl("/api/v1/version", { cache: "no-store", signal });
        if (!res.ok) return null;
        const body: unknown = await res.json();
        return isJson(body) && typeof body.version === "string" ? body.version : null;
      } catch {
        return null;
      }
    },
  };
}

/** Whether `a` and `b` name the same release (ignores a leading `v` and `+build` metadata). */
export function sameVersion(a: string, b: string): boolean {
  const norm = (v: string) => v.replace(/^v/, "").split("+")[0];
  return norm(a) === norm(b);
}
