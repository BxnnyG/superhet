import { beforeEach, expect, it, vi } from "vitest";
import { AudioController } from "./controller";
import type { AudioEngine } from "./engine";
import type { AudioFrame } from "./frame";
import { listenKey } from "./listen";

class FakeSocket {
  sent: string[] = [];
  readyState = 1;
  binaryType = "blob";
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  send(data: string) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
  }
}

function setup() {
  const engine = {
    setVfos: vi.fn(),
    setGain: vi.fn(),
    onFrame: vi.fn(),
    setTargetMs: vi.fn(),
    enable: vi.fn(),
    disable: vi.fn().mockResolvedValue(undefined),
    debug: vi.fn(),
  };
  const sockets: FakeSocket[] = [];
  const audio = new AudioController({
    device: "dev0",
    engine: engine as unknown as AudioEngine,
    createSocket: () => {
      const s = new FakeSocket();
      sockets.push(s);
      return s as unknown as WebSocket;
    },
  });
  audio.start();
  sockets[0]?.onopen?.();
  const subscribed = () => {
    const last = sockets[0]?.sent.at(-1);
    return last ? (JSON.parse(last) as { vfos: number[] }).vfos : null;
  };
  const frame = (vfoId: number, powerDbfs = -80, stereo = false): AudioFrame =>
    ({ vfoId, powerDbfs, squelchOpen: true, stereo }) as unknown as AudioFrame;
  const text = (msg: unknown) => sockets[0]?.onmessage?.({ data: JSON.stringify(msg) });
  const feed = (f: AudioFrame) => (audio as unknown as { onFrame(f: AudioFrame): void }).onFrame(f);
  return { audio, engine, subscribed, frame, feed, text };
}

beforeEach(() => window.localStorage.clear());

it("new VFOs listen by default and are all subscribed", () => {
  const { audio, engine, subscribed } = setup();
  audio.setVfos([1, 2]);
  expect(subscribed()).toEqual([1, 2]);
  expect(engine.setVfos).toHaveBeenLastCalledWith(new Set([1, 2]));
  expect(audio.getSnapshot().levels[1]?.listening).toBe(true);
  expect(audio.getSnapshot().levels[2]?.listening).toBe(true);
});

it("a VFO that is not listened to leaves the mix and the subscription", () => {
  const { audio, engine, subscribed, frame, feed } = setup();
  audio.setVfos([1, 2, 3]);
  audio.setListening(2, false);
  expect(subscribed()).toEqual([1, 3]);
  expect(engine.setVfos).toHaveBeenLastCalledWith(new Set([1, 3]));
  expect(audio.getSnapshot().levels[2]?.listening).toBe(false);
  feed(frame(2));
  expect(engine.onFrame).not.toHaveBeenCalled();
  feed(frame(3));
  expect(engine.onFrame).toHaveBeenCalledTimes(1);
  audio.setListening(2, true);
  expect(subscribed()).toEqual([1, 2, 3]);
});

it("the active VFO stays subscribed for its meter, but is not played", () => {
  const { audio, engine, subscribed, frame, feed } = setup();
  audio.setVfos([1, 2]);
  audio.setListening(1, false);
  audio.setActive(1);
  expect(subscribed()).toEqual([1, 2]);
  expect(engine.setVfos).toHaveBeenLastCalledWith(new Set([2]));
  feed(frame(1, -70));
  expect(engine.onFrame).not.toHaveBeenCalled();
  expect(audio.getMeter(1)?.powerDbfs).toBe(-70);
  audio.setActive(2);
  expect(subscribed()).toEqual([2]);
});

it("several VFOs can play at once", () => {
  const { audio, frame, feed, engine } = setup();
  audio.setVfos([1, 2]);
  feed(frame(1));
  feed(frame(2));
  expect(engine.onFrame).toHaveBeenCalledTimes(2);
});

it("persists the listen set per device and restores it", () => {
  const first = setup();
  first.audio.setVfos([1, 2]);
  first.audio.setListening(2, false);
  expect(window.localStorage.getItem(listenKey("dev0"))).toBe('{"silent":[2]}');
  const second = setup();
  second.audio.setVfos([1, 2, 3]);
  expect(second.audio.getSnapshot().levels[2]?.listening).toBe(false);
  expect(second.audio.getSnapshot().levels[3]?.listening).toBe(true);
  expect(second.subscribed()).toEqual([1, 3]);
});

it("forgets the listen setting of a deleted VFO", () => {
  const { audio } = setup();
  audio.setVfos([1, 2]);
  audio.setListening(2, false);
  audio.setVfos([1]);
  expect(window.localStorage.getItem(listenKey("dev0"))).toBeNull();
  audio.setVfos([1, 2]);
  expect(audio.getSnapshot().levels[2]?.listening).toBe(true);
});

it("keeps about the last seconds of channel levels per VFO", () => {
  const { audio, frame, feed } = setup();
  audio.setVfos([1]);
  const now = vi.spyOn(performance, "now");
  now.mockReturnValue(1000);
  feed(frame(1, -90));
  now.mockReturnValue(5000);
  feed(frame(1, -80));
  now.mockReturnValue(6500);
  feed(frame(1, -70));
  expect(audio.getRecentLevels(1, 3000, 6500)).toEqual([-80, -70]);
  expect(audio.getRecentLevels(2, 3000, 6500)).toEqual([]);
  // Beyond the 5 s retention the oldest sample is gone for good.
  now.mockReturnValue(6200);
  expect(audio.getRecentLevels(1, 10_000, 6200)).toEqual([-80, -70]);
  now.mockRestore();
});

const rdsMsg = (vfo: number, extra: Record<string, unknown> = {}) => ({
  v: 1,
  type: "rds",
  vfo,
  synced: true,
  pi: "D3C2",
  pty: 10,
  tp: null,
  ta: null,
  ms: null,
  ps: "SUPERHET",
  rt: null,
  ...extra,
});

it("keeps the RDS state of subscribed VFOs and drops it when they go", () => {
  const { audio, text } = setup();
  audio.setVfos([1, 2]);
  text(rdsMsg(1));
  text(rdsMsg(2, { ps: "OTHER   " }));
  expect(audio.getSnapshot().rds[1]?.ps).toBe("SUPERHET");
  expect(audio.getSnapshot().rds[2]?.ps).toBe("OTHER   ");
  // An unchanged state does not notify again.
  const listener = vi.fn();
  audio.subscribe(listener);
  text(rdsMsg(1));
  expect(listener).not.toHaveBeenCalled();
  text(rdsMsg(1, { rt: "Now" }));
  expect(listener).toHaveBeenCalledTimes(1);
  // VFO 2 disappears.
  audio.setVfos([1]);
  expect(audio.getSnapshot().rds[2]).toBeUndefined();
  expect(audio.getSnapshot().rds[1]?.rt).toBe("Now");
  // Messages for VFOs we do not follow are ignored.
  text(rdsMsg(5));
  expect(audio.getSnapshot().rds[5]).toBeUndefined();
});

it("an empty RDS state from the daemon clears the display", () => {
  const { audio, text } = setup();
  audio.setVfos([1]);
  text(rdsMsg(1));
  expect(audio.getSnapshot().rds[1]).toBeDefined();
  text(rdsMsg(1, { synced: false, pi: null, pty: null, ps: null }));
  expect(audio.getSnapshot().rds[1]).toBeUndefined();
});

it("a retune clears the RDS state at once, a fine tuning step does not", () => {
  const { audio, text } = setup();
  audio.setVfos([1]);
  audio.noteFrequency(1, 99_500_000);
  text(rdsMsg(1));
  audio.noteFrequency(1, 99_501_000);
  expect(audio.getSnapshot().rds[1]).toBeDefined();
  audio.noteFrequency(1, 100_100_000);
  expect(audio.getSnapshot().rds[1]).toBeUndefined();
});

const tonesMsg = (vfo: number, extra: Record<string, unknown> = {}) => ({
  v: 1,
  type: "tones",
  vfo,
  ctcss_hz: 88.5,
  dtmf_count: 0,
  dtmf_tail: "",
  ...extra,
});

it("accumulates DTMF digits from the running count and lets the user clear them", () => {
  const { audio, text } = setup();
  audio.setVfos([1, 2]);
  text(tonesMsg(1, { dtmf_count: 2, dtmf_tail: "12" }));
  expect(audio.getSnapshot().tones[1]).toEqual({ ctcssHz: 88.5, digits: "12", count: 2 });
  const listener = vi.fn();
  audio.subscribe(listener);
  // A repeat of the same state does not notify.
  text(tonesMsg(1, { dtmf_count: 2, dtmf_tail: "12" }));
  expect(listener).not.toHaveBeenCalled();
  text(tonesMsg(1, { dtmf_count: 3, dtmf_tail: "123" }));
  expect(audio.getSnapshot().tones[1]?.digits).toBe("123");
  audio.clearDigits(1);
  expect(audio.getSnapshot().tones[1]?.digits).toBe("");
  text(tonesMsg(1, { dtmf_count: 3, dtmf_tail: "123" }));
  expect(audio.getSnapshot().tones[1]?.digits).toBe("");
  text(tonesMsg(1, { dtmf_count: 4, dtmf_tail: "1234" }));
  expect(audio.getSnapshot().tones[1]?.digits).toBe("4");
  // VFOs we do not follow are ignored, and an unsubscribed VFO loses its state.
  text(tonesMsg(5));
  expect(audio.getSnapshot().tones[5]).toBeUndefined();
  text(tonesMsg(2));
  audio.setVfos([1]);
  expect(audio.getSnapshot().tones[2]).toBeUndefined();
});

it("an empty tone state or a retune clears the tone display", () => {
  const { audio, text } = setup();
  audio.setVfos([1]);
  audio.noteFrequency(1, 446_006_250);
  text(tonesMsg(1));
  audio.noteFrequency(1, 446_007_000);
  expect(audio.getSnapshot().tones[1]).toBeDefined();
  text(tonesMsg(1, { ctcss_hz: null }));
  expect(audio.getSnapshot().tones[1]).toBeUndefined();
  text(tonesMsg(1));
  audio.noteFrequency(1, 446_100_000);
  expect(audio.getSnapshot().tones[1]).toBeUndefined();
});

it("exposes the stereo lock of the latest frame", () => {
  const { audio, feed, frame } = setup();
  audio.setVfos([1]);
  feed(frame(1, -50, true));
  expect(audio.getMeter(1)?.stereo).toBe(true);
  feed(frame(1, -50, false));
  expect(audio.getMeter(1)?.stereo).toBe(false);
});

it("the master volume scales every listened VFO and is persisted", () => {
  const { audio, engine } = setup();
  audio.setVfos([1, 2]);
  audio.setVolume(1, 1);
  expect(engine.setGain).toHaveBeenLastCalledWith(1, 1);
  engine.setGain.mockClear();
  audio.setMasterVolume(0.5);
  expect(audio.getSnapshot().master).toBe(0.5);
  // Both curves are squared: 1 * 0.25 for VFO 1, 0.64 * 0.25 for VFO 2 (default volume 0.8).
  expect(engine.setGain).toHaveBeenCalledWith(1, 0.25);
  expect(engine.setGain).toHaveBeenCalledWith(2, expect.closeTo(0.16, 6));
  audio.setVolume(1, 0.5);
  expect(engine.setGain).toHaveBeenLastCalledWith(1, 0.0625);
  expect(window.localStorage.getItem("superhet.audio.master.v1")).toBe("0.5");
  const reloaded = setup();
  expect(reloaded.audio.getSnapshot().master).toBe(0.5);
  reloaded.audio.setMasterVolume(1);
  expect(window.localStorage.getItem("superhet.audio.master.v1")).toBeNull();
});

it("keeps the extended RDS state with its station and drops it on a PI change", () => {
  const { audio, text } = setup();
  audio.setVfos([1]);
  const detail = { v: 1, type: "rds_detail", vfo: 1, ecc: "E0" };
  // Without a basic state the extended one is stale.
  text(detail);
  expect(audio.getSnapshot().rds[1]).toBeUndefined();
  text(rdsMsg(1));
  text(detail);
  text(rdsMsg(1, { rt: "Now" }));
  expect(audio.getSnapshot().rds[1]?.detail?.ecc).toBe("E0");
  text(rdsMsg(1, { pi: "1234" }));
  expect(audio.getSnapshot().rds[1]?.detail).toBeUndefined();
});
