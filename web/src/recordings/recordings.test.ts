import { describe, expect, it, vi } from "vitest";
import { RecordingError, createRecordingsApi, fileUrl, parseConfig, parseRecording } from "./api";
import {
  endReason,
  formatBytes,
  formatClock,
  groupRecordings,
  iqRingChoices,
  iqRingWindow,
  listRows,
  replayChoices,
  ringCost,
  runningFor,
  subtitle,
} from "./model";

const wire = {
  id: 7,
  kind: "audio",
  source: "scanner",
  state: "recording",
  title: "Tower",
  device: "dev0",
  vfo: 2,
  freq_hz: 118_300_000,
  mode: "am",
  started_ms: 1000,
  stopped_ms: null,
  duration_ms: 65_000,
  size_bytes: 2048,
  keep: true,
  meta: { end_reason: "limit" },
};

describe("recordings model", () => {
  it("parses a recording and rejects garbage", () => {
    const r = parseRecording(wire);
    expect(r).toMatchObject({ id: 7, vfo: 2, freqHz: 118_300_000, keep: true, owner: null });
    expect(parseRecording({ ...wire, kind: "video" })).toBeNull();
    expect(parseRecording({ ...wire, state: "weird" })).toBeNull();
    expect(parseRecording(null)).toBeNull();
  });

  it("formats durations, sizes and subtitles", () => {
    expect(formatClock(65_000)).toBe("1:05");
    expect(formatClock(3_723_000)).toBe("1:02:03");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(3.4 * 1024 * 1024)).toBe("3.40 MB");
    const r = parseRecording(wire);
    expect(r).not.toBeNull();
    if (r === null) return;
    expect(subtitle(r)).toContain("AM");
    expect(subtitle(r)).toContain("Scanner hit");
    expect(endReason(r)).toMatch(/limit/);
    expect(runningFor([r], 2)).toBe(r);
    expect(runningFor([r], 3)).toBeNull();
  });

  it("offers only replay lengths the server buffers", () => {
    expect(replayChoices(60)).toEqual([10, 30, 60]);
    expect(replayChoices(30)).toEqual([10, 30]);
    expect(replayChoices(5)).toEqual([]);
  });

  it("parses the config with defaults", () => {
    expect(
      parseConfig({ available: true, replay_seconds: 120, hit_recording: ["dev0", 5] }),
    ).toMatchObject({
      available: true,
      replaySeconds: 120,
      hitRecording: ["dev0"],
    });
    expect(parseConfig(undefined).replaySeconds).toBe(60);
  });

  it("builds file URLs", () => {
    expect(fileUrl(3)).toBe("/api/v1/recordings/3/file");
    expect(fileUrl(3, { download: true })).toBe("/api/v1/recordings/3/file?download=true");
    expect(fileUrl(3, { part: "meta" })).toBe("/api/v1/recordings/3/file?part=meta");
  });
});

describe("grouped replays and the IQ ring", () => {
  const clip = (id: number, group?: string) => {
    const r = parseRecording({ ...wire, id, source: "replay", meta: group ? { group } : {} });
    if (r === null) throw new Error("fixture");
    return r;
  };

  it("clusters clips saved together under one header", () => {
    const items = [clip(9, "g1"), clip(8), clip(7, "g1"), clip(6, "g1")];
    expect(groupRecordings(items).map((g) => [g.group, g.items.map((r) => r.id)])).toEqual([
      ["g1", [9, 7, 6]],
      [null, [8]],
    ]);
    expect(listRows(items).map((r) => (r.type === "header" ? `h${r.count}` : r.rec.id))).toEqual([
      "h3",
      9,
      7,
      6,
      8,
    ]);
    expect(parseRecording({ ...wire, meta: { group: "g1" } })?.group).toBe("g1");
    expect(parseRecording(wire)?.group).toBeNull();
  });

  it("offers IQ lengths the ring holds and states its cost", () => {
    expect(iqRingChoices(45.9)).toEqual([10, 30]);
    expect(iqRingChoices(3.9)).toEqual([3]);
    expect(iqRingChoices(0.9)).toEqual([]);
    // 512 MB cap at 2.4 MS/s: 120 s configured, 85 s fit. Without a cut, the configured window.
    const rate = { bytesPerSecond: 4_800_000 };
    expect(iqRingWindow({ ...rate, seconds: 120, capacityBytes: 512 * 1024 * 1024 })).toBe(89);
    expect(iqRingWindow({ ...rate, seconds: 60, capacityBytes: 360_000_000 })).toBe(60);
    expect(ringCost({ bytesPerSecond: 4_800_000, capacityBytes: 360_000_000 })).toBe(
      "343 MB of memory, 4.58 MB/s of IQ",
    );
    expect(ringCost({ bytesPerSecond: 0, capacityBytes: 1024 * 1024 })).toBe("1.00 MB");
  });
});

describe("recordings api", () => {
  const reply = (status: number, body: unknown) =>
    vi.fn(async () => new Response(JSON.stringify(body), { status }));

  it("lists with query parameters", async () => {
    const f = reply(200, { recordings: [wire], next_before: 7 });
    const api = createRecordingsApi(f as unknown as typeof fetch);
    const page = await api.list({ dev: "dev0", kind: "audio", q: "tow" });
    expect(page.items).toHaveLength(1);
    expect(page.nextBefore).toBe(7);
    const url = String((f.mock.calls[0] as unknown[])[0]);
    expect(url).toContain("dev=dev0");
    expect(url).toContain("kind=audio");
  });

  it("starts an audio recording with the wire body", async () => {
    const f = reply(201, wire);
    const api = createRecordingsApi(f as unknown as typeof fetch);
    await api.start("dev0", { kind: "audio", vfo: 2, gated: true });
    const init = (f.mock.calls[0] as unknown[])[1] as RequestInit;
    expect(JSON.parse(String(init.body))).toMatchObject({ kind: "audio", vfo: 2, gated: true });
  });

  it("turns refusals into readable errors", async () => {
    const api = createRecordingsApi(
      reply(507, { ok: false, code: "quota_full", error: "x" }) as unknown as typeof fetch,
    );
    await expect(api.start("dev0", { kind: "audio", vfo: 1, gated: false })).rejects.toMatchObject({
      status: 507,
      code: "quota_full",
    });
    const forbidden = createRecordingsApi(
      reply(403, { error: "forbidden" }) as unknown as typeof fetch,
    );
    await expect(forbidden.remove(1)).rejects.toBeInstanceOf(RecordingError);
  });

  it("saves all receivers as a group and reads the IQ ring", async () => {
    const f = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            group: "g1",
            recordings: [{ ...wire, meta: { group: "g1" } }],
            skipped: [3, "x"],
          }),
          { status: 201 },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            enabled: true,
            seconds: 60,
            capacity_bytes: 360_000_000,
            dumpable_seconds: 12.5,
            rate: 2_400_000,
            bytes_per_second: 4_800_000,
          }),
        ),
      );
    const api = createRecordingsApi(f as unknown as typeof fetch);
    const saved = await api.saveAllReplays("dev0", 300);
    expect(saved).toMatchObject({ group: "g1", skipped: [3] });
    expect(saved.recordings[0]?.group).toBe("g1");
    const [url, init] = f.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("/api/v1/devices/dev0/replay/save-all");
    expect(JSON.parse(String(init.body))).toEqual({ seconds: 300 });
    const ring = await api.iqRing("dev0");
    expect(ring).toMatchObject({ enabled: true, seconds: 60, dumpableSeconds: 12.5 });
    expect(String((f.mock.calls[1] as unknown[])[0])).toBe("/api/v1/devices/dev0/iq-ring");
  });
});
