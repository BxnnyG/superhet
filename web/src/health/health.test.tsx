import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { diagnose, formatDuration, probeReady, type Observation, type Probe } from "./model";
import { HealthMonitor } from "./monitor";
import { OutageBanner } from "./OutageBanner";

const fine: Observation = {
  framesStale: false,
  probe: { kind: "ok" },
  unreachable: 0,
  signal: null,
  deviceOnline: true,
};

describe("diagnose", () => {
  const signal = { lostSinceMs: 5, attempts: 3, lastError: "no RTL-SDR device found" };
  const cause = (o: Partial<Observation>) => diagnose({ ...fine, ...o })?.cause ?? null;

  it("names one cause, the deepest first", () => {
    expect(cause({})).toBeNull();
    expect(cause({ probe: { kind: "unreachable" }, unreachable: 1 })).toBeNull();
    expect(cause({ probe: { kind: "unreachable" }, unreachable: 2 })).toBe("server");
    expect(cause({ probe: { kind: "not_ready", failed: ["database", "nats"] } })).toBe("bus");
    expect(cause({ deviceOnline: false, framesStale: true, signal })).toBe("device");
    expect(cause({ signal, framesStale: true })).toBe("signal");
    expect(cause({ framesStale: true })).toBe("stream");
    expect(cause({ probe: { kind: "not_ready", failed: ["database"] } })).toBe("database");
  });

  it("says what happens next and what the last attempt found", () => {
    expect(diagnose({ ...fine, signal })?.detail).toContain("attempt 3 (no RTL-SDR device found)");
  });

  it("formats durations", () => {
    expect([4_200, 125_000, 3_780_000].map(formatDuration)).toEqual([
      "4 s",
      "2 min 5 s",
      "1 h 3 min",
    ]);
  });

  it("reads /readyz", async () => {
    const answer = (status: number, body: string) =>
      probeReady(() => Promise.resolve(new Response(body, { status })));
    await expect(answer(200, "ok")).resolves.toEqual({ kind: "ok" });
    await expect(answer(503, "not ready: database, nats")).resolves.toEqual({
      kind: "not_ready",
      failed: ["database", "nats"],
    });
    await expect(answer(502, "Bad gateway")).resolves.toEqual({ kind: "unreachable" });
    await expect(probeReady(() => Promise.reject(new Error("offline")))).resolves.toEqual({
      kind: "unreachable",
    });
  });
});

describe("HealthMonitor", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  function rig() {
    const state = { frames: 0, flowing: true, probe: { kind: "ok" } as Probe, recovered: 0 };
    const monitor = new HealthMonitor({
      frames: () => (state.flowing ? ++state.frames : state.frames),
      probe: () => Promise.resolve(state.probe),
      onRecover: () => state.recovered++,
    });
    monitor.start();
    return { state, monitor };
  }
  const wait = (s: number) => vi.advanceTimersByTimeAsync(s * 1000);

  it("raises a problem when frames stop and clears it by itself", async () => {
    const { state, monitor } = rig();
    await wait(30);
    expect(monitor.getSnapshot().problem).toBeNull();
    state.flowing = false;
    await wait(7);
    expect(monitor.getSnapshot().problem?.cause).toBe("stream");
    const { since } = monitor.getSnapshot();
    await wait(10);
    expect(monitor.getSnapshot().since).toBe(since);
    expect(monitor.getSnapshot().now - since).toBeGreaterThanOrEqual(10_000);
    state.flowing = true;
    await wait(2);
    expect(monitor.getSnapshot().problem).toBeNull();
    expect(state.recovered).toBe(1);
    monitor.stop();
  });

  it("reloads after a short database outage that left an error behind", async () => {
    const { state, monitor } = rig();
    state.probe = { kind: "not_ready", failed: ["database"] };
    monitor.setInputs({ signal: null, deviceOnline: true, error: "unavailable" });
    await wait(6);
    expect(monitor.getSnapshot().problem?.cause).toBe("database");
    state.probe = { kind: "ok" };
    await wait(3);
    expect(monitor.getSnapshot().problem).toBeNull();
    expect(state.recovered).toBeGreaterThanOrEqual(1);
    // The same error text does not cause a reload on every probe.
    const count = state.recovered;
    await wait(20);
    expect(state.recovered).toBeLessThanOrEqual(count + 1);
    monitor.stop();
  });

  it("shows cause, duration and next step, and nothing when all is well", () => {
    const { container, rerender } = render(
      <OutageBanner health={{ problem: null, since: 0, now: 0 }} />,
    );
    expect(container).toBeEmptyDOMElement();
    const problem = diagnose({ ...fine, framesStale: true });
    rerender(<OutageBanner health={{ problem, since: 1_000, now: 66_000 }} />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "No spectrum data is arriving · for 1 min 5 sReconnecting the stream.",
    );
  });
});
