// The watchdog: samples the frame counter once a second, asks /readyz now and then, and keeps
// one current problem with the time it started.

import {
  diagnose,
  FIRST_FRAME_MS,
  FRAME_STALE_MS,
  type Probe,
  type Problem,
  type SignalLoss,
} from "./model";

const TICK_MS = 1_000;
const PROBE_MS = 5_000;
const PROBE_DEGRADED_MS = 2_000;

export interface HealthSnapshot {
  problem: Problem | null;
  /** When the current outage began (it may have changed its cause since). */
  since: number;
  now: number;
}

export interface MonitorInputs {
  signal: SignalLoss | null;
  deviceOnline: boolean;
  /** Error text currently shown, or "": the server is asked more often while there is one. */
  error: string;
}

export interface MonitorOptions {
  frames: () => number;
  probe: () => Promise<Probe>;
  /** See `setRecover`. */
  onRecover?: () => void;
  now?: () => number;
}

export class HealthMonitor {
  private inputs: MonitorInputs = { signal: null, deviceOnline: true, error: "" };
  private snapshot: HealthSnapshot = { problem: null, since: 0, now: 0 };
  private readonly listeners = new Set<() => void>();
  private readonly now: () => number;
  private timer: ReturnType<typeof setInterval> | undefined;
  private frames = 0;
  private framesAt = 0;
  private seenFrame = false;
  private probe: Probe = { kind: "ok" };
  private probedAt = 0;
  private probing = false;
  private unreachable = 0;
  private recoveredError = "";
  private recover: () => void;
  private readonly onVisible = () => {
    // Timers of a sleeping or hidden tab say nothing about the stream.
    if (document.visibilityState === "visible") this.framesAt = this.now();
  };

  constructor(private readonly opts: MonitorOptions) {
    this.now = opts.now ?? Date.now;
    this.recover = opts.onRecover ?? (() => undefined);
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getSnapshot = (): HealthSnapshot => this.snapshot;

  /** Called when something that failed works again: reload what was read during the outage. */
  setRecover(recover: () => void): void {
    this.recover = recover;
  }

  setInputs(inputs: MonitorInputs): void {
    this.inputs = inputs;
  }

  start(): void {
    if (this.timer !== undefined) return;
    this.frames = this.opts.frames();
    this.framesAt = this.probedAt = this.now();
    this.seenFrame = false;
    this.timer = setInterval(() => this.tick(), TICK_MS);
    document.addEventListener("visibilitychange", this.onVisible);
  }

  stop(): void {
    clearInterval(this.timer);
    this.timer = undefined;
    document.removeEventListener("visibilitychange", this.onVisible);
  }

  private tick(): void {
    const now = this.now();
    const frames = this.opts.frames();
    if (frames !== this.frames) {
      this.frames = frames;
      this.framesAt = now;
      this.seenFrame = true;
    }
    this.evaluate();
    const degraded =
      this.snapshot.problem !== null || this.inputs.error !== "" || this.probe.kind !== "ok";
    if (!this.probing && now - this.probedAt >= (degraded ? PROBE_DEGRADED_MS : PROBE_MS)) {
      this.probing = true;
      this.probedAt = now;
      void this.opts.probe().then((probe) => this.probed(probe));
    }
  }

  private probed(probe: Probe): void {
    this.probing = false;
    const was = this.probe.kind;
    this.probe = probe;
    this.unreachable = probe.kind === "unreachable" ? this.unreachable + 1 : 0;
    if (this.timer === undefined) return;
    const hadProblem = this.snapshot.problem !== null;
    this.evaluate();
    const { error } = this.inputs;
    if (error === "") this.recoveredError = "";
    if (probe.kind !== "ok" || this.snapshot.problem !== null || hadProblem) return;
    // Back to ready without a banner in between, or an error left over from a short outage.
    if (was !== "ok" || (error !== "" && error !== this.recoveredError)) {
      this.recoveredError = error;
      this.recover();
    }
  }

  private evaluate(): void {
    const now = this.now();
    const limit = this.seenFrame ? FRAME_STALE_MS : FIRST_FRAME_MS;
    const problem = diagnose({
      framesStale: now - this.framesAt > limit,
      probe: this.probe,
      unreachable: this.unreachable,
      signal: this.inputs.signal,
      deviceOnline: this.inputs.deviceOnline,
    });
    const before = this.snapshot;
    if (problem === null) {
      if (before.problem === null) return;
      this.snapshot = { problem: null, since: 0, now };
      this.recover();
    } else {
      let since = before.problem === null ? now : before.since;
      // The daemon knows when the samples stopped; the page may have been opened later.
      const lost = problem.cause === "signal" ? this.inputs.signal?.lostSinceMs : undefined;
      if (lost !== undefined && lost > 0 && lost < since) since = lost;
      this.snapshot = { problem, since, now };
    }
    for (const listener of this.listeners) listener();
  }
}
