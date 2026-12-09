// The scheduled update of the aircraft database (ADR-0035):
//   GET / PUT /api/v1/admin/adsb/aircraft-db/auto

import { isRec } from "../spectrum/api";

export type AutoMode = "off" | "weekly" | "monthly";

export const AUTO_MODES: readonly AutoMode[] = ["off", "weekly", "monthly"];

export type AutoResult = "updated" | "unchanged" | "failed";

export interface AutoUpdate {
  /** The mode in force (the default is weekly once the database was downloaded). */
  mode: AutoMode;
  /** What the admin chose; null while the default applies. */
  configured: AutoMode | null;
  /** The installed database came from the download, so it can be kept current. */
  eligible: boolean;
  installed: boolean;
  lastAttemptMs: number | null;
  lastSuccessMs: number | null;
  lastResult: AutoResult | null;
  message: string;
  failures: number;
  nextRunMs: number | null;
  /** What the source says about how often it changes. */
  sourceCadence: string;
}

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const mode = (v: unknown): AutoMode | null =>
  typeof v === "string" && (AUTO_MODES as readonly string[]).includes(v) ? (v as AutoMode) : null;

export function parseAutoUpdate(raw: unknown): AutoUpdate | null {
  if (!isRec(raw)) return null;
  const current = mode(raw.mode);
  if (current === null) return null;
  const result = raw.last_result;
  return {
    mode: current,
    configured: mode(raw.configured),
    eligible: raw.eligible === true,
    installed: raw.installed === true,
    lastAttemptMs: num(raw.last_attempt_ms),
    lastSuccessMs: num(raw.last_success_ms),
    lastResult:
      result === "updated" || result === "unchanged" || result === "failed" ? result : null,
    message: typeof raw.message === "string" ? raw.message : "",
    failures: num(raw.failures) ?? 0,
    nextRunMs: num(raw.next_run_ms),
    sourceCadence: typeof raw.source_cadence === "string" ? raw.source_cadence : "",
  };
}
