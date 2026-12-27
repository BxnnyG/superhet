// Is the receiver actually receiving? Puts together what the browser can observe (frames, the
// state document, the device list, /readyz) and names one cause when it is not.

export type Cause = "server" | "bus" | "signal" | "device" | "stream" | "database";

/** Result of one look at the server's /readyz. */
export type Probe =
  { kind: "ok" } | { kind: "not_ready"; failed: string[] } | { kind: "unreachable" };

/** The device daemon's report that no samples arrive (state document `signal`). */
export interface SignalLoss {
  lostSinceMs: number;
  attempts: number;
  lastError: string;
}

/** Without a frame for this long the picture counts as frozen. */
export const FRAME_STALE_MS = 5_000;
/** The first frame after loading may take longer (socket, device list, daemon). */
export const FIRST_FRAME_MS = 10_000;

export interface Observation {
  /** Milliseconds by which the next frame is overdue beyond its limit. */
  framesStale: boolean;
  probe: Probe;
  /** Probes in a row that got no answer. */
  unreachable: number;
  signal: SignalLoss | null;
  /** False once the device list says the daemon does not answer. */
  deviceOnline: boolean;
}

export interface Problem {
  cause: Cause;
  title: string;
  /** What happens next, and what the last attempt said. */
  detail: string;
}

/** Whether the cause stops reception (the database does not). */
export const stopsReception = (cause: Cause): boolean => cause !== "database";

export function diagnose(o: Observation): Problem | null {
  const failed = o.probe.kind === "not_ready" ? o.probe.failed : [];
  if (o.probe.kind === "unreachable" && (o.unreachable >= 2 || o.framesStale)) {
    return {
      cause: "server",
      title: "No connection to the Superhet server",
      detail: "Reconnecting automatically.",
    };
  }
  if (failed.includes("nats")) {
    return {
      cause: "bus",
      title: "The message bus is down: no spectrum, audio or control",
      detail: "The services reconnect by themselves once it is back.",
    };
  }
  if (!o.deviceOnline && o.framesStale) {
    return {
      cause: "device",
      title: "The receiver service is not responding",
      detail: "Waiting for it to come back.",
    };
  }
  if (o.signal) {
    const attempts = o.signal.attempts;
    return {
      cause: "signal",
      title: "No signal from the receiver",
      detail:
        (attempts === 0 ? "Reopening the device" : `Reopening the device, attempt ${attempts}`) +
        (o.signal.lastError === "" ? "." : ` (${o.signal.lastError}).`) +
        " Tuning, receivers and decoders are kept.",
    };
  }
  if (o.framesStale) {
    return {
      cause: "stream",
      title: "No spectrum data is arriving",
      detail: "Reconnecting the stream.",
    };
  }
  if (failed.includes("database")) {
    return {
      cause: "database",
      title: "The database is not reachable",
      detail: "Reception continues; saving, signing in and history do not work until it is back.",
    };
  }
  return null;
}

/** `8 s`, `2 min 5 s`, `1 h 3 min`. */
export function formatDuration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m} min ${s % 60} s` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

export async function probeReady(fetchImpl: typeof fetch = fetch): Promise<Probe> {
  try {
    const res = await fetchImpl("/readyz", {
      cache: "no-store",
      signal: AbortSignal.timeout(3_000),
    });
    if (res.ok) return { kind: "ok" };
    const text = await res.text();
    const match = /^not ready: (.+)$/.exec(text.trim());
    if (res.status === 503 && match?.[1]) {
      return { kind: "not_ready", failed: match[1].split(",").map((s) => s.trim()) };
    }
    // A reverse proxy answering for a server that is gone.
    return { kind: "unreachable" };
  } catch {
    return { kind: "unreachable" };
  }
}
