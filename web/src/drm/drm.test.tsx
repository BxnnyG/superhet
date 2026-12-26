import { act, render, renderHook, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EventApi } from "../decoders/api";
import { parseEvent, type DecoderEvent } from "../decoders/events";
import { DecoderEventStore } from "../decoders/store";
import { describeEvent } from "../decoders/render";
import { enterDigital } from "../digital/actions";
import { DigitalDock } from "../digital/DigitalDock";
import { DIGITAL_MODES, digitalMode, digitalOnVfo } from "../digital/modes";
import { m17Routes } from "../m17/audio";
import { PluginStore } from "../plugins/store";
import { DRM_ID, drm as drmManifest, fakePluginApi, instance } from "../plugins/testing";
import { vfo } from "../shell/fixtures";
import { toasts } from "../ui";
import { DrmNow } from "./DrmNow";
import {
  EMPTY_STATUS,
  modeLabel,
  parseService,
  parseStatus,
  playingService,
  serviceFacts,
  serviceName,
  signalGrade,
  timeLabel,
  type DrmStatus,
} from "./model";

// The dock polls the status document; the tests set what it answers.
let polled: { status: DrmStatus; stale: boolean } = { status: EMPTY_STATUS, stale: false };
vi.mock("./useDrmStatus", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./useDrmStatus")>()),
  useDrmStatus: vi.fn(() => polled),
}));

beforeEach(() => {
  localStorage.clear();
  toasts.clear();
  polled = { status: EMPTY_STATUS, stale: false };
});
afterEach(() => vi.useRealTimers());

const READY = { state: "ready", path: "/usr/bin/dream", codecs: { aac: "ready", xhe_aac: false } };
const SERVICE = {
  index: 1,
  id: "4D2",
  label: "Superhet Test",
  audio: true,
  codec: "AAC",
  stereo: false,
  bitrate_kbps: 20.96,
  selected: true,
  playable: true,
};
const LOCKED = {
  tool: READY,
  locked: true,
  signal: { snr_db: 33, mer_db: 45, doppler_hz: 0.4, delay_ms: 2.1 },
  stages: { io: "ok", time: "ok", frame: "ok", fac: "ok", sdc: "ok", msc: "ok" },
  mode: {
    robustness: "B",
    bandwidth_khz: 10,
    interleaver: "long",
    sdc_mode: "16-QAM",
    msc_mode: "64-QAM",
    protection_a: 0,
    protection_b: 1,
    audio_services: 1,
    data_services: 0,
  },
  services: [SERVICE],
  text: "Now playing: a test tone",
  time_utc: "2026-12-22T19:30",
  if_level_db: -10,
};
const doc = (over: Record<string, unknown> = {}): DrmStatus =>
  parseStatus({ status: { ...LOCKED, ...over } });

describe("DRM model", () => {
  it("reads the status document of a locked station", () => {
    const s = doc();
    expect(s.locked).toBe(true);
    expect(s.tool).toMatchObject({ state: "ready", aac: "ready", xheAac: false });
    expect(s.signal).toMatchObject({ snrDb: 33, merDb: 45 });
    expect(s.stages).toMatchObject({ fac: "ok", sdc: "ok", msc: "ok" });
    expect(s.mode).toMatchObject({ robustness: "B", bandwidthKhz: 10, mscMode: "64-QAM" });
    expect(s.services).toHaveLength(1);
    expect(s.text).toBe("Now playing: a test tone");
    expect(modeLabel(s.mode)).toBe("10 kHz mode B, 64-QAM");
    expect(timeLabel(s.timeUtc)).toBe("19:30 UTC");
  });

  it("copes with an empty or foreign document", () => {
    expect(parseStatus(null)).toEqual(EMPTY_STATUS);
    expect(parseStatus({ status: 5 })).toEqual(EMPTY_STATUS);
    expect(parseStatus({ status: { tool: { state: "wat" } } }).tool.state).toBe("unknown");
    expect(modeLabel(null)).toBe("");
    expect(timeLabel("nonsense")).toBeNull();
  });

  it("reads services and tells a station from a data service", () => {
    expect(parseService({ label: "x" })).toBeNull();
    const data = parseService({ index: 2, id: "E1", label: "", audio: false, codec: "" });
    expect(data).toMatchObject({ audio: false, playable: true });
    expect(serviceName(data!)).toBe("Service E1");
    expect(serviceFacts(data!)).toBe("data");
    const station = parseService(SERVICE)!;
    expect(serviceFacts(station)).toBe("AAC, mono, 21.0 kbit/s");
    const stereo = parseService({ ...SERVICE, codec: "HE-AAC v2", stereo: true, bitrate_kbps: 32 });
    expect(serviceFacts(stereo!)).toBe("HE-AAC v2, stereo, 32.0 kbit/s");
  });

  it("plays the selected service, else the first audio one", () => {
    const two = doc({
      services: [
        { ...SERVICE, index: 1, id: "A", audio: false, selected: false },
        { ...SERVICE, index: 2, id: "B", selected: false },
      ],
    });
    expect(playingService(two)?.id).toBe("B");
    expect(playingService(doc())?.id).toBe("4D2");
    expect(playingService(EMPTY_STATUS)).toBeNull();
  });

  it("grades the signal by its SNR, and none without a lock", () => {
    const grade = (snr: number | null, locked = true) =>
      signalGrade(doc({ locked, signal: snr === null ? {} : { snr_db: snr } }));
    expect(grade(28)).toBe("good");
    expect(grade(15)).toBe("fair");
    expect(grade(6)).toBe("poor");
    expect(grade(null)).toBe("fair");
    expect(grade(28, false)).toBe("none");
  });
});

describe("DRM mode", () => {
  it("is one picker entry of the DRM plugin on a 10 kHz VFO", () => {
    const mode = digitalMode("drm");
    expect(DIGITAL_MODES.filter((m) => m.pluginId === DRM_ID)).toHaveLength(1);
    expect(mode.vfo).toMatchObject({ mode: "nfm", bandwidthHz: 10_000, squelchDbfs: null });
    expect(mode.hints).toEqual([]);
    expect(mode.expect).toContain("RTL-SDR");
    expect(mode.expect).toContain("xHE-AAC");
    expect(mode.eventKinds).toEqual(["drm.signal", "drm.service", "drm.text", "drm.mode"]);
  });

  it("is found on its VFO", () => {
    const list = [instance({ id: "a", plugin_id: DRM_ID, vfo: 1 })];
    expect(digitalOnVfo(list, "dev0", 1)[0]?.mode.id).toBe("drm");
  });

  it("starts the plugin on the VFO after the notice is confirmed", async () => {
    const fake = fakePluginApi([drmManifest], []);
    const store = new PluginStore(fake.api);
    await store.refresh();
    const updateVfo = vi.fn();
    const ctx = { store, device: "dev0", vfo: vfo(1), updateVfo };
    expect(await enterDigital(ctx, digitalMode("drm"))).toBe("notice");
    expect(await enterDigital(ctx, digitalMode("drm"), true)).toBe("started");
    expect(fake.api.start).toHaveBeenCalledWith(
      expect.objectContaining({ pluginId: DRM_ID, vfo: 1 }),
    );
    expect(updateVfo).toHaveBeenCalledWith(
      1,
      expect.objectContaining({ mode: "nfm", bandwidthHz: 10_000 }),
    );
  });

  it("routes its decoded audio like the other digital voice plugins", () => {
    const list = [
      instance({ id: "a", plugin_id: DRM_ID, vfo: 2, audio_vfo: 1073741900 }),
      instance({ id: "b", plugin_id: DRM_ID, vfo: 3, device: "dev1", audio_vfo: 1073741901 }),
    ];
    expect(m17Routes(list, "dev0")).toEqual({ audioVfos: [1073741900], receivers: [2] });
  });
});

function ev(id: number, kind: string, data: Record<string, unknown>): DecoderEvent {
  const e = parseEvent({
    id,
    ts_ms: 1_700_000_000_000 + id * 1000,
    device: "dev0",
    vfo: 1,
    freq_hz: 6_075_000,
    mode: "nfm",
    kind,
    source: DRM_ID,
    value: "",
    meta: { instance: "i-1", data },
  });
  if (!e) throw new Error("fixture");
  return e;
}

describe("DRM events in the log", () => {
  it("shows a service with its coding and bit rate", () => {
    const view = describeEvent(ev(1, "drm.service", { ...SERVICE, summary: "x" }));
    expect(view.label).toBe("Station");
    expect(view.headline).toBe("Superhet Test");
    expect(view.detail).toBe("AAC, mono, 21.0 kbit/s");
    expect(view.fields).toContainEqual({ label: "Service ID", value: "4D2", mono: true });
    expect(view.tone).toBe("accent");
  });

  it("warns about a service this Dream cannot decode", () => {
    const view = describeEvent(
      ev(2, "drm.service", { ...SERVICE, codec: "xHE-AAC", playable: false }),
    );
    expect(view.tone).toBe("warn");
    expect(view.fields.find((f) => f.label === "Playable")?.value).toContain("fdk-aac");
  });

  it("shows text messages, the mode and the lock", () => {
    const text = describeEvent(ev(3, "drm.text", { text: "News at ten", label: "Superhet Test" }));
    expect(text).toMatchObject({ label: "Text", headline: "Superhet Test", detail: "News at ten" });
    const mode = describeEvent(
      ev(4, "drm.mode", {
        robustness: "B",
        bandwidth_khz: 10,
        interleaver: "long",
        sdc_mode: "16-QAM",
        msc_mode: "64-QAM",
        protection_a: 0,
        protection_b: 1,
      }),
    );
    expect(mode.headline).toBe("10 kHz mode B, 64-QAM");
    expect(mode.fields).toContainEqual({
      label: "Protection (A / B)",
      value: "0 / 1",
      mono: false,
    });
    const lock = describeEvent(
      ev(5, "drm.signal", { locked: true, snr_db: 33.2, bandwidth_khz: 10 }),
    );
    expect(lock).toMatchObject({ headline: "Signal locked", tone: "success", tags: ["10 kHz"] });
    expect(lock.fields).toContainEqual({ label: "SNR", value: "33.2 dB", mono: false });
    const lost = describeEvent(ev(6, "drm.signal", { locked: false }));
    expect(lost).toMatchObject({ headline: "Signal lost", tone: "neutral" });
  });

  it("falls back to the generic view for a malformed event", () => {
    const view = describeEvent(ev(7, "drm.text", { text: 5 }));
    expect(view.label).not.toBe("Text");
  });
});

describe("DRM now receiving", () => {
  it("shows the station, its facts, the text message, the mode and the quality", () => {
    render(<DrmNow status={doc()} stale={false} running />);
    expect(screen.getByTestId("drm-station-name")).toHaveTextContent("Superhet Test");
    expect(screen.getByTestId("drm-station")).toHaveTextContent("AAC, mono, 21.0 kbit/s");
    expect(screen.getByTestId("drm-text")).toHaveTextContent("Now playing: a test tone");
    expect(screen.getByText("Good signal")).toBeInTheDocument();
    expect(screen.getByText("10 kHz mode B, 64-QAM")).toBeInTheDocument();
    expect(screen.getByTestId("drm-quality")).toHaveTextContent("SNR 33.0 dB · MER 45.0 dB");
    expect(screen.getByText("19:30 UTC")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Receiver stages" })).toHaveTextContent("MSC");
  });

  it("lists the other services of the multiplex", () => {
    const status = doc({
      services: [SERVICE, { ...SERVICE, index: 2, id: "5E", label: "Second", selected: false }],
    });
    render(<DrmNow status={status} stale={false} running />);
    const others = screen.getAllByTestId("drm-other-service");
    expect(others).toHaveLength(1);
    expect(others[0]).toHaveTextContent("Second");
  });

  it("says it is searching while there is no lock, and waiting when the decoder is not running", () => {
    const idle = parseStatus({ status: { tool: READY, locked: false } });
    const { rerender } = render(<DrmNow status={idle} stale={false} running />);
    expect(screen.getByText("Searching for a DRM signal")).toBeInTheDocument();
    expect(screen.queryByTestId("drm-station")).toBeNull();
    rerender(<DrmNow status={idle} stale={false} running={false} />);
    expect(screen.getByText("Waiting for the decoder")).toBeInTheDocument();
  });

  it("does not claim a station when the status is stale", () => {
    render(<DrmNow status={doc()} stale running />);
    expect(screen.getByText("Status unavailable")).toBeInTheDocument();
    expect(screen.queryByTestId("drm-station")).toBeNull();
  });

  it("explains a service it cannot decode and a missing AAC library", () => {
    const xhe = doc({ services: [{ ...SERVICE, codec: "xHE-AAC", playable: false }] });
    const { unmount } = render(<DrmNow status={xhe} stale={false} running />);
    expect(screen.getByTestId("drm-unplayable")).toHaveTextContent("fdk-aac");
    unmount();
    const noAac = doc({ tool: { ...READY, codecs: { aac: "missing", xhe_aac: false } } });
    render(<DrmNow status={noAac} stale={false} running />);
    expect(screen.getByTestId("drm-no-aac")).toHaveTextContent("libfaad_drm");
  });

  it("asks for Dream instead of showing a channel when it is not installed or too old", () => {
    const missing = parseStatus({
      status: {
        tool: { state: "missing", message: "Dream is not installed.", searched: ["PATH (empty)"] },
      },
    });
    const { unmount } = render(<DrmNow status={missing} stale={false} running />);
    const box = screen.getByTestId("drm-needs-tool");
    expect(box).toHaveTextContent("Needs Dream");
    expect(box).toHaveTextContent("SUPERHET_DREAM_PATH");
    expect(box).toHaveTextContent("Looked for: PATH (empty)");
    unmount();
    const old = parseStatus({
      status: { tool: { state: "unsupported", detail: "dream has no --status-file" } },
    });
    render(<DrmNow status={old} stale={false} running />);
    expect(screen.getByTestId("drm-needs-tool")).toHaveTextContent("Dream is too old");
    expect(screen.getByTestId("drm-needs-tool")).toHaveTextContent("--status-file");
  });

  it("shows a tool that cannot be started as an error", () => {
    const failed = parseStatus({ status: { tool: { state: "failed", detail: "cannot start" } } });
    render(<DrmNow status={failed} stale={false} running />);
    expect(screen.getByTestId("drm-tool-failed")).toHaveTextContent("cannot start");
  });
});

describe("DRM in the output dock", () => {
  const flush = () => act(() => new Promise<void>((r) => setTimeout(r, 0)));

  async function setup(events: DecoderEvent[]) {
    const fake = fakePluginApi([drmManifest], [instance({ id: "i-1", plugin_id: DRM_ID, vfo: 1 })]);
    const store = new PluginStore(fake.api);
    const eventApi = {
      list: vi.fn<EventApi["list"]>(() => Promise.resolve({ events, next: null })),
      clear: vi.fn<EventApi["clear"]>(() => Promise.resolve(0)),
    } satisfies EventApi;
    const events$ = new DecoderEventStore({
      device: "dev0",
      api: eventApi,
      createSocket: () => ({ close() {} }) as unknown as WebSocket,
    });
    render(
      <DigitalDock
        plugins={store}
        device="dev0"
        vfos={[vfo(1, { freqHz: 6_075_000 })]}
        selectedId={1}
        createEvents={() => events$}
      />,
    );
    store.start();
    await flush();
    return store;
  }

  it("shows the station above the log, and the log lists the station, text and lock events", async () => {
    polled = { status: doc(), stale: false };
    const store = await setup([
      ev(3, "drm.text", { text: "News at ten", label: "Superhet Test" }),
      ev(2, "drm.service", { ...SERVICE, summary: "x" }),
      ev(1, "drm.signal", { locked: true, summary: "x" }),
    ]);
    const dock = screen.getByTestId("digital-dock");
    expect(dock).toHaveAttribute("aria-label", "DRM decoder output");
    expect(within(dock).getByTestId("drm-station-name")).toHaveTextContent("Superhet Test");
    // The lock, the station and the text are rows; the station is also a badge in the header.
    const rows = within(dock).getAllByRole("row");
    expect(rows).toHaveLength(4);
    expect(rows[1]).toHaveTextContent("News at ten");
    expect(rows[2]).toHaveTextContent("AAC, mono, 21.0 kbit/s");
    expect(within(dock).getAllByText("Superhet Test").length).toBeGreaterThanOrEqual(2);
    store.stop();
  });

  it("says that Dream is needed, in the header and in the panel", async () => {
    polled = {
      status: parseStatus({ status: { tool: { state: "missing", searched: [] } } }),
      stale: false,
    };
    const store = await setup([]);
    const dock = screen.getByTestId("digital-dock");
    expect(within(dock).getByText("needs Dream")).toBeInTheDocument();
    expect(within(dock).getByTestId("drm-needs-tool")).toHaveTextContent("Needs Dream");
    expect(screen.getByTestId("dock-empty")).toHaveTextContent("Waiting for Dream");
    store.stop();
  });

  it("says what to expect while nothing was received yet", async () => {
    polled = { status: parseStatus({ status: { tool: READY, locked: false } }), stale: false };
    const store = await setup([]);
    expect(screen.getByTestId("dock-empty")).toHaveTextContent("RTL-SDR");
    expect(screen.getByText("Searching for a DRM signal")).toBeInTheDocument();
    store.stop();
  });
});

describe("useDrmStatus", () => {
  it("polls the status of the instance and goes stale when the poll fails", async () => {
    vi.useFakeTimers();
    const { useDrmStatus: real } =
      await vi.importActual<typeof import("./useDrmStatus")>("./useDrmStatus");
    const fetchStatus = vi
      .fn<(id: string, signal: AbortSignal) => Promise<DrmStatus>>()
      .mockResolvedValueOnce(doc())
      .mockRejectedValueOnce(new Error("down"));
    const { result } = renderHook(() => real("i-1", fetchStatus));
    expect(result.current.status).toEqual(EMPTY_STATUS);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(result.current.status.services[0]?.label).toBe("Superhet Test");
    expect(result.current.stale).toBe(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1100);
    });
    expect(fetchStatus).toHaveBeenCalledTimes(2);
    expect(result.current.stale).toBe(true);
    // Without an instance nothing is polled.
    const idle = renderHook(() => real(null, fetchStatus));
    expect(idle.result.current).toEqual({ status: EMPTY_STATUS, stale: false });
    expect(fetchStatus).toHaveBeenCalledTimes(2);
  });
});

describe("DRM transmission details", () => {
  const signal = {
    ...LOCKED.signal,
    wmer_db: 41.5,
    dc_freq_hz: 6000,
    sample_offset_hz: -0.25,
  };

  it("shows every value Dream reports and all six lamps", () => {
    render(<DrmNow status={doc({ signal })} stale={false} running />);
    const text = screen.getByTestId("drm-details").textContent ?? "";
    for (const expected of [
      "WMER (MSC)41.5 dB",
      "Doppler0.40 Hz",
      "Delay spread2.10 ms",
      "IF level-10.0 dB",
      "DC carrier at6000 Hz",
      "Sample rate offset-0.25 Hz",
      "SDC modulation16-QAM",
      "Interleaverlong",
      "Protection A / B0 / 1",
      "Data services0",
    ]) {
      expect(text).toContain(expected);
    }
    const lamps = screen.getByRole("group", { name: "Receiver stages" });
    expect(lamps).toHaveTextContent("IOTimeFrameFACSDCMSC");
  });

  it("keeps the lamps while still searching", () => {
    const stages = { io: "ok", time: "ok", frame: "none" };
    render(<DrmNow status={doc({ locked: false, stages })} stale={false} running />);
    expect(screen.getByRole("group", { name: "Receiver stages" })).toHaveTextContent("Frame");
    expect(screen.queryByTestId("drm-details")).not.toBeInTheDocument();
  });
});
