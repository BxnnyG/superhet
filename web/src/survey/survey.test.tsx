import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { BookmarkApi } from "../bookmarks/api";
import type { Bookmark } from "../bookmarks/model";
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
import type { SurveySettings } from "./api";
import { SettingsCard } from "./SettingsCard";
import {
  addChannel,
  bookmarkFor,
  createScannerList,
  digitalProtocolOf,
  listName,
} from "./bookmarks";
import {
  daysText,
  formatMhz,
  formatSpan,
  heatColor,
  minutesText,
  parseMinutes,
  passProgress,
  passText,
  rasterise,
  sinceOf,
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

describe("schedule and pass helpers", () => {
  it("reads and writes weekly windows", () => {
    const settings = parseSettings({
      enabled: true,
      schedule: {
        kind: "windows",
        windows: [{ days: 0b0011111, start_min: 1320, end_min: 360 }],
        utc_offset_min: 60,
      },
    });
    expect(settings.schedule).toEqual({
      kind: "windows",
      windows: [{ days: 31, startMin: 1320, endMin: 360 }],
      utcOffsetMin: 60,
    });
    expect(settingsBody(settings)).toMatchObject({
      schedule: {
        kind: "windows",
        windows: [{ days: 31, start_min: 1320, end_min: 360 }],
        utc_offset_min: 60,
      },
    });
  });

  it("formats times and weekdays", () => {
    expect(minutesText(1320)).toBe("22:00");
    expect(minutesText(1440)).toBe("24:00");
    expect(parseMinutes("06:30")).toBe(390);
    expect(parseMinutes("25:00")).toBeNull();
    expect(parseMinutes("nope")).toBeNull();
    expect(daysText(127)).toBe("every day");
    expect(daysText(0b0100001)).toBe("Mon, Sat");
  });

  it("reports the pass with its remaining time and ETA", () => {
    const status = parseStatus({
      state: "running",
      phase: "watch",
      pass: {
        kind: "watch",
        number: 3,
        done: 12,
        total: 40,
        remaining_s: 5400,
        eta_ms: Date.now() + 5_400_000,
        started_ms: 1_000,
        previous_started_ms: 500,
      },
    });
    const pass = status?.pass;
    expect(pass).toBeTruthy();
    if (!pass) return;
    expect(passText(pass)).toMatch(/^Round 3: 12 of 40 hops, estimated 1.5 h left, done around /);
    expect(passProgress(pass)).toBeCloseTo(0.3);
    expect(passText({ ...pass, etaMs: null })).toMatch(/waiting for the device/);
    expect(sinceOf("pass", 500, 10_000)).toBe(500);
    expect(sinceOf("pass", null, 100_000_000)).toBe(100_000_000 - 86_400_000);
    expect(sinceOf("3600", null, 10_000_000)).toBe(10_000_000 - 3_600_000);
  });
});

describe("api", () => {
  it("asks for what changed and parses it", async () => {
    const fetchImpl = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({
          v: 1,
          since_ms: 5,
          now_ms: 9,
          new: [{ id: 1, freq_hz: 466_075_000, class: "pocsag", confirmed: true }],
          silent: [{ id: 2, freq_hz: 433_920_000, class: "ism433" }],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    const changes = await createSurveyApi(fetchImpl).changes("dev0", 5);
    expect(fetchImpl.mock.calls[0]?.[0]).toBe("/api/v1/admin/survey/dev0/changes?since_ms=5");
    expect(changes.added[0]?.confirmed).toBe(true);
    expect(changes.silent[0]?.cls).toBe("ism433");
  });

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
    expect(api.exportUrl("dev0", "jsonl", { classes: ["pocsag"], confirmed: true })).toBe(
      "/api/v1/admin/survey/dev0/export?class=pocsag&confirmed=true&format=jsonl",
    );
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
  confirmed: false,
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
        pass: {
          kind: "discovery",
          number: 0,
          done: 1,
          total: 4,
          remaining_s: 9,
          eta_ms: Date.now() + 9_000,
          started_ms: null,
          previous_started_ms: null,
        },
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
    changes: vi.fn().mockResolvedValue({
      sinceMs: 1,
      nowMs: 2,
      added: [channel({ id: 5, freqHz: 466_500_000, label: "Fresh signal" })],
      silent: [channel({ id: 6, freqHz: 433_920_000, label: "Quiet signal" })],
    }),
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
  const saved: Bookmark[] = [];
  const bookmarkApi = {
    list: vi.fn().mockImplementation(() => Promise.resolve(saved)),
    create: vi.fn().mockResolvedValue(undefined),
    update: vi.fn().mockResolvedValue(undefined),
    bulk: vi.fn().mockImplementation((items: unknown[]) => Promise.resolve(items.length)),
    listGroups: vi.fn().mockResolvedValue([]),
    createGroup: vi.fn().mockResolvedValue({ id: "g1", name: "x", position: 0 }),
  };
  render(
    <SurveySection
      api={api}
      deviceApi={deviceApi}
      vfoApi={vfoApi as unknown as VfoApi}
      pluginApi={pluginApi as unknown as PluginApi}
      bookmarkApi={bookmarkApi as unknown as BookmarkApi}
    />,
  );
  return { api, vfoApi, pluginApi, bookmarkApi, saved };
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
    expect(
      screen.getByText(/Discovery sweep: 1 of 4 hops, estimated 9 s left/),
    ).toBeInTheDocument();
    expect(screen.getByText(/one long-dwell round/i)).toBeInTheDocument();
    expect(screen.getByText(/Checking 466\.075 MHz with multimon-ng/)).toBeInTheDocument();
    expect(screen.getAllByText(/about 2 h/).length).toBeGreaterThan(0);
    expect(screen.getByText(/1 not yet watched with the long dwell/)).toBeInTheDocument();
    expect(screen.getByText("466.075 MHz")).toBeInTheDocument();
    expect(screen.getAllByText("82 %").length).toBeGreaterThan(0);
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
    const group = within(csv.parentElement as HTMLElement);
    expect(group.getByRole("link", { name: "JSON Lines" })).toHaveAttribute(
      "href",
      expect.stringContaining("format=jsonl"),
    );
    expect(group.getByRole("link", { name: /^JSON$/ })).toBeTruthy();
  });

  it("shows what changed: new channels and ones that went silent", async () => {
    const { api } = mount();
    await flush();
    await flush();
    expect(api.changes).toHaveBeenCalledWith("dev0", expect.any(Number), expect.anything());
    expect(screen.getByText("Fresh signal")).toBeInTheDocument();
    expect(screen.getByText("Quiet signal")).toBeInTheDocument();
    expect(screen.getByText(/New \(1\)/)).toBeInTheDocument();
    expect(screen.getByText(/Gone silent \(1\)/)).toBeInTheDocument();
  });

  it("adds a channel to the bookmarks and to the scanner list without duplicating", async () => {
    const { bookmarkApi, saved } = mount();
    await flush();
    await flush();
    fireEvent.click(screen.getByText("466.075 MHz"));
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Add to bookmarks" }));
    await flush();
    expect(bookmarkApi.create).toHaveBeenCalledTimes(1);
    const made = bookmarkApi.create.mock.calls[0]?.[0] as ReturnType<typeof bookmarkFor>;
    expect(made.freqHz).toBe(466_075_000);
    expect(made.mode).toBe("nfm");
    expect(made.digital?.protocol).toBe("pocsag");
    expect(made.scan.include).toBe(false);
    // The same channel exists now: the scanner list only flags it.
    saved.push({ ...made, id: "b1", createdMs: 0, updatedMs: 0 });
    fireEvent.click(screen.getByRole("button", { name: "Add to scanner list" }));
    await flush();
    expect(bookmarkApi.create).toHaveBeenCalledTimes(1);
    expect(bookmarkApi.update).toHaveBeenCalledWith("b1", {
      scan: { include: true, priority: null, dwellMs: null },
    });
  });
});

describe("scanner list from survey channels", () => {
  it("maps survey classes to digital modes", () => {
    expect(digitalProtocolOf("pocsag")).toBe("pocsag");
    expect(digitalProtocolOf("tetra")).toBe("tetra");
    expect(digitalProtocolOf("pmr446_digital")).toBe("dmr");
    expect(digitalProtocolOf("ism433")).toBe("ism");
    expect(digitalProtocolOf("fm_broadcast")).toBeNull();
    expect(digitalProtocolOf("unknown")).toBeNull();
    expect(listName(["pocsag", "tetra"], new Date("2026-12-22T10:00:00Z"))).toBe(
      "Survey: POCSAG, TETRA (2026-12-22)",
    );
  });

  it("creates one group, flags existing bookmarks and skips what cannot be scanned", async () => {
    const pager = (id: number, hz: number) => channel({ id, freqHz: hz, confirmed: true });
    const tetra = channel({
      id: 9,
      freqHz: 392_000_000,
      cls: "tetra",
      suggest: { mode: null, bandwidthHz: null, pluginId: "org.superhet.decoder.tetra" },
    });
    const channels = vi.fn().mockResolvedValue({
      total: 3,
      channels: [pager(1, 466_075_000), pager(2, 466_100_000), tetra],
    });
    const survey = { channels } as unknown as SurveyApi;
    const existing: Bookmark = {
      ...bookmarkFor(pager(2, 466_100_000)),
      id: "old",
      createdMs: 0,
      updatedMs: 0,
    };
    const bookmarks = {
      list: vi.fn().mockResolvedValue([existing]),
      listGroups: vi.fn().mockResolvedValue([]),
      createGroup: vi.fn().mockResolvedValue({ id: "g1", name: "n", position: 0 }),
      bulk: vi.fn().mockImplementation((items: unknown[]) => Promise.resolve(items.length)),
      update: vi.fn().mockResolvedValue(undefined),
    } as unknown as BookmarkApi;
    const r = await createScannerList(survey, bookmarks, "dev0", { confirmed: true }, "Survey: x");
    expect(r).toMatchObject({ matched: 3, added: 1, flagged: 1, already: 0, skipped: 1 });
    expect(bookmarks.createGroup).toHaveBeenCalledWith("Survey: x");
    const sent = (bookmarks.bulk as ReturnType<typeof vi.fn>).mock.calls[0]?.[0] as Array<{
      freqHz: number;
      groupId: string;
      scan: { include: boolean };
    }>;
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ freqHz: 466_075_000, groupId: "g1", scan: { include: true } });
    expect(bookmarks.update).toHaveBeenCalledWith("old", {
      scan: { include: true, priority: null, dwellMs: null },
    });
    // Nothing the scanner can tune: no group is created.
    channels.mockResolvedValue({ total: 1, channels: [tetra] });
    const none = await createScannerList(survey, bookmarks, "dev0", {}, "Survey: y");
    expect(none).toMatchObject({ added: 0, skipped: 1 });
    expect(bookmarks.createGroup).toHaveBeenCalledTimes(1);
  });
});

describe("review regressions", () => {
  const settingsOf = (schedule: object) => parseSettings({ enabled: true, schedule });
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const offset = -new Date().getTimezoneOffset();

  it("saves a schedule whose offset went stale, with the zone", () => {
    const onSave = vi.fn<(s: SurveySettings) => void>();
    const stale = settingsOf({
      kind: "nightly",
      start_hour: 1,
      end_hour: 5,
      utc_offset_min: offset + 60,
    });
    render(<SettingsCard settings={stale} saving={false} onSave={onSave} />);
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    expect(onSave.mock.calls[0]?.[0].schedule).toMatchObject({
      utcOffsetMin: offset,
      timeZone: zone,
    });
  });

  it("keeps the remaining window after removing the first one, and takes a whole day", () => {
    const onSave = vi.fn<(s: SurveySettings) => void>();
    const two = settingsOf({
      kind: "windows",
      windows: [
        { days: 127, start_min: 60, end_min: 120 },
        { days: 127, start_min: 600, end_min: 660 },
      ],
      utc_offset_min: offset,
      time_zone: zone,
    });
    render(<SettingsCard settings={two} saving={false} onSave={onSave} />);
    fireEvent.click(screen.getByRole("button", { name: "Remove window 1" }));
    const from = screen.getByLabelText<HTMLInputElement>("From");
    const until = screen.getByLabelText<HTMLInputElement>("Until");
    expect([from.value, until.value]).toEqual(["10:00", "11:00"]);
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    expect(onSave.mock.calls[0]?.[0].schedule).toMatchObject({
      windows: [{ days: 127, startMin: 600, endMin: 660 }],
    });
    fireEvent.change(from, { target: { value: "00:00" } });
    fireEvent.blur(from);
    fireEvent.change(until, { target: { value: "00:00" } });
    fireEvent.blur(until);
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    expect(onSave.mock.calls[1]?.[0].schedule).toMatchObject({
      windows: [{ days: 127, startMin: 0, endMin: 1440 }],
    });
  });

  const saved = (c: SurveyChannel, over: Partial<Bookmark> = {}): Bookmark => ({
    ...bookmarkFor(c),
    id: "old",
    createdMs: 0,
    updatedMs: 0,
    ...over,
  });
  const api = (existing: Bookmark[]) => ({
    list: vi.fn().mockResolvedValue(existing),
    listGroups: vi.fn().mockResolvedValue([{ id: "g7", name: "Survey: x", position: 0 }]),
    createGroup: vi.fn(),
    create: vi.fn().mockResolvedValue(undefined),
    bulk: vi.fn().mockImplementation((items: unknown[]) => Promise.resolve(items.length)),
    update: vi.fn().mockResolvedValue(undefined),
  });
  const surveyOf = (...channels: SurveyChannel[]) =>
    ({
      channels: vi.fn().mockResolvedValue({ total: channels.length, channels }),
    }) as unknown as SurveyApi;

  it("does not duplicate a bookmark when the survey refined the frequency", async () => {
    const before = channel({ freqHz: 466_075_000 });
    const refined = channel({ freqHz: 466_076_400 });
    const bookmarks = api([saved(before)]);
    const asApi = bookmarks as unknown as BookmarkApi;
    expect(await addChannel(asApi, refined, false)).toBe("exists");
    expect(bookmarks.create).not.toHaveBeenCalled();
    // The neighbour channel is another one.
    expect(await addChannel(asApi, channel({ freqHz: 466_087_500 }), false)).toBe("added");
  });

  it("reuses the group of the same name and creates none without new channels", async () => {
    const known = channel({ id: 1, freqHz: 466_075_000 });
    const added = channel({ id: 2, freqHz: 466_200_000 });
    const bookmarks = api([saved(known)]);
    const asApi = bookmarks as unknown as BookmarkApi;
    const flagOnly = await createScannerList(surveyOf(known), asApi, "dev0", {}, "Survey: x");
    expect(flagOnly).toMatchObject({ added: 0, flagged: 1, groupName: null });
    expect(bookmarks.listGroups).not.toHaveBeenCalled();
    const rerun = await createScannerList(surveyOf(added), asApi, "dev0", {}, "Survey: x");
    expect(rerun).toMatchObject({ added: 1, groupName: "Survey: x", reused: true });
    expect(bookmarks.createGroup).not.toHaveBeenCalled();
    expect(bookmarks.bulk.mock.calls[0]?.[0]).toMatchObject([{ groupId: "g7" }]);
  });
});
