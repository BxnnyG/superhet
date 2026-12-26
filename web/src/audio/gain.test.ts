import { describe, expect, it } from "vitest";
import { estimateLatency, outputLatencyMs, transitMs, volumeToGain } from "./gain";

describe("volumeToGain", () => {
  it("is a squared curve, clamped, 0 when muted", () => {
    expect(volumeToGain(1)).toBe(1);
    expect(volumeToGain(0.5)).toBeCloseTo(0.25);
    expect(volumeToGain(2)).toBe(1);
    expect(volumeToGain(-1)).toBe(0);
    expect(volumeToGain(0.8, true)).toBe(0);
    expect(volumeToGain(NaN)).toBe(0);
  });
});

describe("latency", () => {
  it("adds transit, buffer and output", () => {
    const t = transitMs(1_000_150, 1_000_000 * 1e6);
    expect(t).toBe(150);
    expect(estimateLatency(t, 100, 12)).toEqual({
      transitMs: 150,
      bufferMs: 100,
      outputMs: 12,
      totalMs: 262,
    });
  });
});

describe("outputLatencyMs", () => {
  it("adds the fixed and the device latency", () => {
    const chrome =
      "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/143.0.0.0 Safari/537.36";
    expect(outputLatencyMs({ baseLatency: 0.01, outputLatency: 0.02 }, chrome)).toBeCloseTo(30);
  });

  it("never touches the getter that can hang Firefox", () => {
    const ctx = {
      baseLatency: 0.01,
      get outputLatency(): number {
        throw new Error("read");
      },
    };
    const firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:162.0) Gecko/20100101 Firefox/162.0";
    expect(outputLatencyMs(ctx, firefox)).toBeCloseTo(10);
  });
});
