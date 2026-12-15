import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceListApi } from "../devices/api";
import type { PluginApi } from "../plugins/api";
import { toasts } from "../ui";
import type { VfoApi } from "../vfo/api";
import {
  createSurveyApi,
  parseChannel,
  parseSettings,
  parseStatus,
  queryString,
  settingsBody,
  type Heatmap,
  type SurveyApi,
  type SurveyChannel,
  type SurveyHop,
} from "./api";
import {
  formatMhz,
  formatSpan,
  heatColor,
  rasterise,
  statusLine,
  summariseHops,
  vfoModeOf,
} from "./model";
import { SurveySection } from "./SurveySection";

beforeEach(() => toasts.clear());

const flush = () => act(() => new Promise<void>((r) => setTimeout(r, 0)));

describe("model", () => {
  it("formats frequencies and spans", () => {
    expect(formatMhz(446_006_250)).toBe("446.00625 MHz");
    expect(formatMhz(93_300_000)).toBe("93.3 MHz");
    expect(formatMhz(100_000_000)).toBe("100.0 MHz");
    expect(formatSpan(45)).toBe("45 s");
    expect(formatSpan(180)).toBe("3 min");
    expect(formatSpan(3 * 3600)).toBe("3 h");
    expect(formatSpan(60 * 3600)).toBe("2.5 days");
  });

  it("rasterises heat cells into hour rows and frequency columns", () => {
    const hour = 3_600_000;
    const now = 100 * hour + 1234;
    const map: Heatmap = {
      cellHz: 25_000,
      fromHz: 446_000_000,
      toHz: 446_200_000,
      cells: [
        { hourMs: 100 * hour, cell: 446_100_000 / 25_000, share: 0.5, maxDb: -50 },
        { hourMs: 99 * hour, cell: 446_100_000 / 25_000, share: 1, maxDb: -40 },
      ],
    };
    const r = rasterise(map, 446_000_000, 446_200_000, 24, now, 8);
    expect(r.rows).toBe(24);
    const last = (r.rows - 1) * 8;
    // 446.1 MHz is the middle of the range: column 4 of 8.
    expect(r.values[last + 4]).toBeCloseTo(0.5);
    expect(r.values[last - 8 + 4]).toBeCloseTo(1);
    expect(Number.isNaN(r.values[0])).toBe(true);
    expect(heatColor(Number.NaN)).toBe("rgba(0,0,0,0)");
  });

  it("summarises hop statistics", () => {
    const hop = (c: number, watched: number, last: number | null): SurveyHop => ({
      centerHz: c,
      loHz: c - 1e6,
      hiHz: c + 1e6,
      discoveryS: 2,
      watchedS: watched,
      passes: 1,
      detections: 0,
      lastObservedMs: last,
      lastWatchedMs: last,
    });
    const s = summariseHops([hop(1, 180, 1000), hop(2, 0, null), hop(3, 60, 500)]);
    expect(s).toEqual({ hops: 3, neverWatched: 1, watchedS: 240, oldestWatchMs: 500 });
  });

  it("describes the run state", () => {
    expect(statusLine(null)).toMatch(/does not answer/);
    const waiting = parseStatus({ state: "waiting", waiting_for: "viewers" });
    expect(statusLine(waiting)).toMatch(/watching or listening/);
    const disc = parseStatus({ state: "running", phase: "discovery", hops: 10, discovery_done: 4 });
    expect(statusLine(disc)).toBe("Discovery sweep 4 of 10 hops");
    expect(vfoModeOf("nfm")).toBe("nfm");
    expect(vfoModeOf(null)).toBeNull();
  });
});

describe("api", () => {
  it("round-trips the settings", () => {
    const settings = parseSettings({
      enabled: true,
      schedule: { kind: "nightly", start_hour: 22, end_hour: 6, utc_offset_min: 60 },
      config: {
        ranges: [{ start_hz: 118e6, end_hz: 137e6, label: "Airband", watch_dwell_s: 300 }],
        exclusions: [],
        mode: "dedicated",
      },
    });
    expect(settings.schedule).toEqual({
      kind: "nightly",
      startHour: 22,
      endHour: 6,
      utcOffsetMin: 60,
    });
    expect(settings.config.ranges[0]?.watchDwellS).toBe(300);
    expect(settings.config.mode).toBe("dedicated");
    expect(settings.config.probes).toBe(true);
    expect(
      settingsBody({ ...settings, config: { ...settings.config, probes: false } }),
    ).toMatchObject({
      config: { probes: false },
    });
    const body = settingsBody(settings) as { config: { ranges: Array<Record<string, unknown>> } };
    expect(body.config.ranges[0]).toEqual({
      start_hz: 118e6,
      end_hz: 137e6,
      label: "Airband",
      watch_dwell_s: 300,
    });
  });

  it("builds queries and export links", () => {
    expect(queryString({})).toBe("");
    expect(queryString({ classes: ["tetra", "pocsag"], minConfidence: 0.5, desc: true })).toBe(
      "?class=tetra%2Cpocsag&min_confidence=0.5&order=desc",
    );
    const api = createSurveyApi(vi.fn());
    expect(api.exportUrl("dev0", "csv", { q: "x", limit: 10, offset: 20 })).toBe(
      "/api/v1/admin/survey/dev0/export?q=x&format=csv",
    );
    expect(api.exportUrl("dev0", "json", {})).toBe("/api/v1/admin/survey/dev0/export?format=json");
  });

  it("parses a channel with evidence and occupancy by hour", () => {
    const c = parseChannel({
      id: 3,
      freq_hz: 466_075_000,
      class: "pocsag",
      label: "POCSAG",
      confidence: 0.8,
      evidence: [{ kind: "prior", detail: "band plan", weight: 0.5 }],
      alternatives: [["dmr", 0.4]],
      occupancy_by_hour: [0.1, null],
      suggest: { mode: "nfm", plugin_id: "org.superhet.decoder.pocsag" },
    });
    expect(c.evidence[0]?.kind).toBe("prior");
    expect(c.alternatives).toEqual([{ cls: "dmr", confidence: 0.4 }]);
    expect(c.byHour).toEqual([0.1, null]);
    expect(c.suggest.pluginId).toBe("org.superhet.decoder.pocsag");
  });
});

const channel = (over: Partial<SurveyChannel> = {}): SurveyChannel => ({
  id: 1,
  freqHz: 466_075_000,
  bandwidthHz: 12_000,
  firstSeenMs: 1_000,
  lastSeenMs: Date.now(),
  observations: 12,
  occupancy: 0.08,
  observedS: 3600,
  activeS: 288,
  peakDb: -44,
  medianDb: -52,
  cls: "pocsag",
  label: "POCSAG paging (466 MHz)",
  confidence: 0.82,
  suggest: { mode: "nfm", bandwidthHz: 12_500, pluginId: "org.superhet.decoder.pocsag" },
  evidence: [{ kind: "prior", detail: "465.900-466.400 MHz: POCSAG paging", weight: 0.5 }],
  alternatives: [],
  byHour: Array.from({ length: 24 }, () => 0.1),
  byWeekday: Array.from({ length: 7 }, () => 0.1),
  probe: null,
  ...over,
});

function mount() {
  const api: SurveyApi = {
    overview: vi.fn().mockResolvedValue({
      device: "dev0",
      settings: parseSettings({}),
      saved: true,
      channels: 1,
      status: parseStatus({
        state: "running",
        phase: "discovery",
        hops: 4,
        discovery_done: 1,
        discovery_estimate_s: 12,
        cycle_estimate_s: 7200,
        hop: {
          index: 1,
          center_hz: 101e6,
          lo_hz: 100e6,
          hi_hz: 102e6,
          dwell_s: 180,
          elapsed_s: 30,
        },
        probe: { freq_hz: 466_075_000, tool: "multimon-ng", elapsed_s: 7 },
      }),
    }),
    saveSettings: vi.fn(),
    start: vi.fn().mockResolvedValue({ status: null, settings: parseSettings({}) }),
    stop: vi.fn().mockResolvedValue({ status: null, settings: parseSettings({}) }),
    channels: vi.fn().mockResolvedValue({ total: 1, channels: [channel()] }),
    channel: vi.fn().mockResolvedValue(channel()),
    removeChannel: vi.fn().mockResolvedValue(undefined),
    hops: vi.fn().mockResolvedValue([
      {
        centerHz: 101e6,
        loHz: 100e6,
        hiHz: 102e6,
        discoveryS: 2,
        watchedS: 0,
        passes: 1,
        detections: 0,
        lastObservedMs: 1,
        lastWatchedMs: null,
      },
    ]),
    heatmap: vi.fn().mockResolvedValue({ cellHz: 25_000, fromHz: 0, toHz: 1, cells: [] }),
    clear: vi.fn().mockResolvedValue(undefined),
    exportUrl: createSurveyApi(vi.fn()).exportUrl,
  };
  const deviceApi: DeviceListApi = {
    list: vi.fn().mockResolvedValue([
      {
        id: "dev0",
        label: "Roof",
        driver: "rtlsdr",
        tuner: "R820T",
        online: true,
        centerHz: 100e6,
        sampleRate: 2_400_000,
        canControl: true,
      },
    ]),
  };
  const vfoApi = { create: vi.fn().mockResolvedValue({ vfo: { id: 7 } }) };
  const pluginApi = { start: vi.fn().mockResolvedValue({}) };
  render(
    <SurveySection
      api={api}
      deviceApi={deviceApi}
      vfoApi={vfoApi as unknown as VfoApi}
      pluginApi={pluginApi as unknown as PluginApi}
    />,
  );
  return { api, vfoApi, pluginApi };
}

describe("SurveySection", () => {
  it("shows progress, the cycle estimate, hops and channels", async () => {
    mount();
    await flush();
    await flush();
    expect(screen.getByText("Running")).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: /discovery sweep/i })).toHaveAttribute(
      "aria-valuenow",
      "25",
    );
    expect(screen.getByText(/one long-dwell round/i)).toBeInTheDocument();
    expect(screen.getByText(/Checking 466\.075 MHz with multimon-ng/)).toBeInTheDocument();
    expect(screen.getAllByText(/about 2 h/).length).toBeGreaterThan(0);
    expect(screen.getByText(/1 not yet watched with the long dwell/)).toBeInTheDocument();
    expect(screen.getByText("466.075 MHz")).toBeInTheDocument();
    expect(screen.getByText("82 %")).toBeInTheDocument();
  });

  it("opens a channel, shows the evidence and tunes there", async () => {
    const { vfoApi } = mount();
    await flush();
    await flush();
    fireEvent.click(screen.getByText("466.075 MHz"));
    await flush();
    expect(screen.getByText(/why this result/i)).toBeInTheDocument();
    expect(screen.getByText(/POCSAG paging/, { selector: "span.break-words" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Tune here" }));
    await flush();
    expect(vfoApi.create).toHaveBeenCalledWith("dev0", {
      freqHz: 466_075_000,
      mode: "nfm",
      bandwidthHz: 12_500,
    });
  });

  it("starts the decoder on a VFO created for the channel", async () => {
    const { pluginApi } = mount();
    await flush();
    await flush();
    fireEvent.click(screen.getByText("466.075 MHz"));
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Start decoder here" }));
    await flush();
    expect(pluginApi.start).toHaveBeenCalledWith({
      pluginId: "org.superhet.decoder.pocsag",
      device: "dev0",
      vfo: 7,
    });
  });

  it("stops the survey and offers the export", async () => {
    const { api } = mount();
    await flush();
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await flush();
    expect(api.stop).toHaveBeenCalledWith("dev0");
    const csv = screen.getByRole("link", { name: /CSV/ });
    expect(csv).toHaveAttribute("href", expect.stringContaining("format=csv"));
    expect(
      within(csv.parentElement as HTMLElement).getByRole("link", { name: /JSON/ }),
    ).toBeTruthy();
  });
});
