import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AuthContext } from "../auth/context";
import { DEVICE_READ_ONLY, NEEDS_OPERATOR, readOnlyOnDevice } from "../auth/permissions";
import { accountStatus, authValue, guestStatus } from "../auth/testing";
import { clockOffset, narrowClock, type ClockSample } from "./clock";
import type { SendControl } from "./control";
import { parseStatus, type TetraStatus, type TetraVoiceSelection } from "./model";
import {
  DEFAULT_SELECTION,
  MAX_VOICE_LIST,
  followCalls,
  groupColor,
  heardText,
  isDirectMode,
  laneBlocks,
  protocolName,
  toggleHold,
  toggleListed,
  unplacedCalls,
} from "./monitor";
import { CONFIRM_MS, TetraMonitor } from "./TetraMonitor";

const NOW = 1_800_000_000_000;

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers({ now: NOW });
});
afterEach(() => vi.useRealTimers());

const CALL = {
  call: "1-77",
  dst: 9001,
  src: 2630001,
  encrypted: false,
  slots: [2],
  started_unix_ms: NOW - 12_000,
};

const doc = (over: Record<string, unknown> = {}) =>
  parseStatus({
    status: {
      tool: { state: "ready" },
      codec: { state: "ready" },
      signal: { sync: true },
      cell: { mcc: 262, mnc: 42, cc: 1, la: 4 },
      now: [CALL],
      timeline: [
        { slot: 1, use: "common-control", from_unix_ms: NOW - 120_000 },
        {
          slot: 2,
          use: "traffic",
          from_unix_ms: NOW - 12_000,
          call: "1-77",
          dst: 9001,
          encrypted: false,
        },
        {
          slot: 3,
          use: "traffic",
          from_unix_ms: NOW - 40_000,
          to_unix_ms: NOW - 30_000,
          call: "1-70",
          dst: 9010,
          encrypted: true,
        },
      ],
      audio: { mode: "auto", blocked: [], preferred: [], call: "1-77", slot: 2 },
      ...over,
    },
  });

const silent = (reason: string, over: Record<string, unknown> = {}) =>
  doc({ audio: { mode: "auto", blocked: [], preferred: [], silent: reason, ...over } });

describe("timeline geometry", () => {
  const segment = (fromMs: number, toMs: number | null) => ({
    slot: 1,
    channel: null,
    use: "traffic",
    fromMs,
    toMs,
    call: null,
    dst: null,
    talker: null,
    encrypted: null,
  });

  it("places blocks in percent of the window and cuts them at its edges", () => {
    const blocks = laneBlocks(
      [
        segment(NOW - 90_000, NOW - 80_000),
        segment(NOW - 70_000, NOW - 45_000),
        segment(NOW - 15_000, null),
      ],
      NOW,
      60_000,
    );
    expect(blocks.map((b) => [b.left, b.width, b.open])).toEqual([
      [0, 25, false],
      [75, 25, true],
    ]);
    expect(laneBlocks([segment(NOW - 90_000, NOW - 80_000)], NOW, 120_000)).toHaveLength(1);
  });

  it("keeps a segment that just began although the clocks differ a little", () => {
    const [block] = laneBlocks([segment(NOW + 300, null)], NOW, 60_000);
    expect(block?.width).toBeGreaterThan(0);
    expect((block?.left ?? 0) + (block?.width ?? 0)).toBeLessThanOrEqual(100);
  });
});

describe("server clock", () => {
  // The server is 100 s ahead of the browser.
  const sample = (at: number, updated: number | null = null): ClockSample => ({
    sentAtMs: at,
    receivedAtMs: at + 20,
    dateMs: Math.floor((at + 100_010) / 1000) * 1000,
    updatedMs: updated,
  });

  it("narrows the offset down from poll to poll", () => {
    let window = narrowClock(null, sample(NOW + 100));
    expect(Math.abs(clockOffset(window) - 100_000)).toBeLessThanOrEqual(600);
    for (let i = 1; i < 20; i++) window = narrowClock(window, sample(NOW + i * 1070));
    expect(Math.abs(clockOffset(window) - 100_000)).toBeLessThan(200);
    // A status the host just received is a server time that has passed: a tighter bound.
    const tight = narrowClock(window, sample(NOW + 30_000, NOW + 30_000 + 100_015));
    expect(Math.abs(clockOffset(tight) - 100_000)).toBeLessThan(200);
  });

  it("starts again when a clock was set, and keeps quiet without a date", () => {
    const window = narrowClock(null, sample(NOW));
    const later = { sentAtMs: NOW, receivedAtMs: NOW, dateMs: NOW - 5000, updatedMs: null };
    expect(clockOffset(narrowClock(window, later))).toBe(-4500);
    expect(narrowClock(window, { ...later, dateMs: null })).toBe(window);
    expect(clockOffset(null)).toBe(0);
  });
});

describe("voice selection", () => {
  const base: TetraVoiceSelection = { ...DEFAULT_SELECTION, blocked: [7], preferred: [8] };

  it("holds a slot, lets go of it and goes back to auto without losing the lists", () => {
    const held = toggleHold(base, 2);
    expect(held).toMatchObject({ mode: "slot", slot: 2, blocked: [7], preferred: [8] });
    expect(toggleHold(held, 3)).toMatchObject({ mode: "slot", slot: 3 });
    expect(toggleHold(held, 2)).toMatchObject({ mode: "auto", slot: null });
    expect(followCalls(held)).toEqual(base);
  });

  it("keeps a number on one list at most and the list short", () => {
    expect(toggleListed(base, "blocked", 8)).toMatchObject({ blocked: [7, 8], preferred: [] });
    expect(toggleListed(base, "blocked", 7).blocked).toEqual([]);
    const full = { ...base, preferred: Array.from({ length: MAX_VOICE_LIST }, (_, i) => i + 100) };
    expect(toggleListed(full, "preferred", 5).preferred).toHaveLength(MAX_VOICE_LIST);
  });

  it("says in words why nothing is heard", () => {
    const text = (status: TetraStatus) => {
      if (status.audio === null) throw new Error("fixture");
      return heardText(status, status.audio);
    };
    expect(text(doc())).toBe("Auto: you hear timeslot 2 · Group 9001 · radio 2630001");
    for (const [reason, words] of [
      ["disabled", "switched off"],
      ["no-codec", "codec is not available"],
      ["no-call", "no call on the air"],
      ["no-voice", "no speech"],
      ["hang", "waiting a moment"],
      ["encrypted", "encrypted"],
      ["slot-unknown", "which timeslot"],
      ["not-selected", "blocked"],
    ] as const) {
      expect(text(silent(reason))).toContain(words);
    }
    const slot = { mode: "slot", selected_slot: 3 };
    expect(text(silent("not-selected", slot))).toBe(
      "Holding timeslot 3: nothing heard, no call on timeslot 3, the held one; other calls are on the air",
    );
    expect(text(silent("no-call", { mode: "ssi", selected_ssi: 9001 }))).toContain(
      "waiting for number 9001",
    );
  });

  it("names colours, protocols and calls without a timeslot", () => {
    expect(groupColor(9001)).toBe(groupColor(9001));
    expect(new Set([9001, 9002, 9003, 9004].map(groupColor)).size).toBeGreaterThan(1);
    expect(protocolName("82(TEXT)")).toBe("Text message");
    expect(protocolName("0A(LIP)")).toBe("Position report");
    expect(protocolName("C1(Other)")).toBe("Data message (other)");
    const status = doc({ now: [CALL, { call: "1-99", dst: 5 }] });
    expect(unplacedCalls(status).map((c) => c.id)).toEqual(["1-99"]);
  });
});

function show(
  status: TetraStatus,
  options: { send?: SendControl; stale?: boolean; wrap?: Parameters<typeof authValue>[0] } = {},
) {
  const send = options.send ?? vi.fn<SendControl>(() => Promise.resolve());
  const element = (next: TetraStatus) => {
    const monitor = (
      <TetraMonitor
        instanceId="i-1"
        poll={{ status: next, stale: options.stale ?? false }}
        running
        events={[]}
        tuning={null}
        send={send}
      />
    );
    return options.wrap === undefined ? (
      monitor
    ) : (
      <AuthContext value={authValue(options.wrap)}>{monitor}</AuthContext>
    );
  };
  const view = render(element(status));
  return { send, update: (next: TetraStatus) => view.rerender(element(next)) };
}

const slot = (n: number) => within(screen.getByTestId(`tetra-slot-${n}`));
const holdButton = (n: number) => slot(n).getByRole("button");

describe("TETRA monitor", () => {
  it("shows four lanes with who is on them, what is encrypted and what is heard", () => {
    show(doc());
    expect(screen.getAllByTestId(/tetra-slot-/)).toHaveLength(4);
    expect(holdButton(1)).toHaveTextContent("Control channel");
    expect(holdButton(2)).toHaveTextContent("Group 9001");
    expect(holdButton(2)).toHaveTextContent("Radio 2630001 · 0:12");
    expect(holdButton(2)).toHaveTextContent("You hear this timeslot");
    const past = slot(3).getByTestId("tetra-block");
    expect(past).toHaveAttribute("data-encrypted", "true");
    expect(past).toHaveAccessibleName("Group 9010 · encrypted · 10 s");
    act(() => vi.advanceTimersByTime(3000));
    expect(holdButton(2)).toHaveTextContent("0:15");
    fireEvent.click(screen.getByRole("radio", { name: "120 s" }));
    expect(screen.getByRole("list", { name: "Timeslot 1, last 120 seconds" })).toBeInTheDocument();
  });

  it("holds a slot with the whole selection and shows only what the decoder reports", () => {
    const lists = { mode: "auto", blocked: [7], preferred: [8], silent: "no-call" };
    const view = show(doc({ audio: lists }));
    fireEvent.click(holdButton(3));
    expect(view.send).toHaveBeenLastCalledWith("i-1", {
      cmd: "voice",
      mode: "slot",
      slot: 3,
      blocked: [7],
      preferred: [8],
    });
    // Not before the decoder says so.
    expect(holdButton(3)).toHaveAttribute("aria-pressed", "false");
    expect(screen.getByTestId("tetra-heard")).toHaveTextContent("Changing…");
    view.update(doc({ audio: { ...lists, mode: "slot", selected_slot: 3 } }));
    expect(holdButton(3)).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("tetra-heard")).toHaveTextContent("Holding timeslot 3");
    expect(screen.getByTestId("tetra-heard")).not.toHaveTextContent("Changing");
    fireEvent.click(screen.getByRole("button", { name: "Auto" }));
    expect(view.send).toHaveBeenLastCalledWith("i-1", {
      cmd: "voice",
      mode: "auto",
      blocked: [7],
      preferred: [8],
    });
  });

  it("says when the decoder does not take a change over", () => {
    show(doc());
    fireEvent.click(holdButton(3));
    act(() => vi.advanceTimersByTime(CONFIRM_MS + 100));
    expect(screen.getByRole("alert")).toHaveTextContent("did not take the change over");
    expect(holdButton(3)).toHaveAttribute("aria-pressed", "false");
  });

  it("says when the request fails", async () => {
    show(doc(), { send: () => Promise.reject(new Error("down")) });
    await act(async () => {
      fireEvent.click(holdButton(3));
      await Promise.resolve();
    });
    expect(screen.getByRole("alert")).toHaveTextContent("The change was not accepted");
  });

  it("prefers and blocks from the list of groups", () => {
    const view = show(
      doc({
        ssis: [{ ssi: 9001, kind: "group", calls: 1, messages: 0 }],
        audio: { mode: "auto", blocked: [], preferred: [5], silent: "no-call" },
      }),
    );
    fireEvent.click(screen.getByRole("radio", { name: /Groups/ }));
    fireEvent.click(screen.getByRole("button", { name: "Block 9001" }));
    expect(view.send).toHaveBeenLastCalledWith("i-1", {
      cmd: "voice",
      mode: "auto",
      blocked: [9001],
      preferred: [5],
    });
    // A second change builds on the first although nothing is confirmed yet.
    fireEvent.click(screen.getByRole("button", { name: "Prefer 5" }));
    expect(view.send).toHaveBeenLastCalledWith("i-1", {
      cmd: "voice",
      mode: "auto",
      blocked: [9001],
      preferred: [],
    });
  });

  it("gives guests, listeners and read-only accounts the picture without the controls", () => {
    for (const status of [guestStatus(), accountStatus("listener")]) {
      const view = render(
        <AuthContext value={authValue(status)}>
          <TetraMonitor
            instanceId="i-1"
            poll={{ status: doc({ neighbours: [{ dl_hz: 392_000_000 }] }), stale: false }}
            running
            events={[]}
            tuning={null}
          />
        </AuthContext>,
      );
      expect(screen.getByTestId("tetra-no-rights")).toHaveTextContent(NEEDS_OPERATOR);
      expect(holdButton(2)).toBeDisabled();
      expect(holdButton(2)).toHaveTextContent("Group 9001");
      expect(screen.getByRole("button", { name: "Auto" })).toBeDisabled();
      fireEvent.click(screen.getByRole("radio", { name: /Neighbours/ }));
      expect(screen.getByRole("button", { name: "Tune to 392.000 MHz" })).toBeDisabled();
      view.unmount();
    }
    const operator = authValue(accountStatus("operator"));
    render(
      <AuthContext value={{ ...operator, permissions: readOnlyOnDevice(operator.permissions) }}>
        <TetraMonitor
          instanceId="i-1"
          poll={{ status: doc(), stale: false }}
          running
          events={[]}
          tuning={null}
        />
      </AuthContext>,
    );
    expect(screen.getByTestId("tetra-no-rights")).toHaveTextContent(DEVICE_READ_ONLY);
    expect(holdButton(2)).toBeDisabled();
  });

  it("freezes and claims nothing while the status is stale", () => {
    show(doc(), { stale: true });
    expect(holdButton(2)).toHaveTextContent("No information");
    expect(holdButton(2)).toBeDisabled();
    expect(screen.getByTestId("tetra-heard")).toHaveTextContent("Status unavailable");
  });

  it("shows one lane with channel A and B in direct mode", () => {
    const status = doc({
      signal: { sync: true, mode: "dmo", channel: "B" },
      cell: null,
      now: [{ call: "d1", mode: "dmo", via: "direct", dst: 9001, talker: 55, channel: "B" }],
      timeline: [
        {
          slot: 1,
          mode: "dmo",
          channel: "B",
          use: "traffic",
          from_unix_ms: NOW - 5000,
          dst: 9001,
        },
      ],
      audio: { mode: "auto", blocked: [], preferred: [], call: "d1" },
    });
    expect(isDirectMode(status)).toBe(true);
    show(status);
    expect(screen.queryByTestId("tetra-slot-1")).toBeNull();
    const lane = within(screen.getByTestId("tetra-dm-lane"));
    expect(lane.getByText("B")).toHaveAttribute("aria-current", "true");
    expect(lane.getByText("A")).not.toHaveAttribute("aria-current");
    expect(screen.getByTestId("tetra-dm-lane")).toHaveTextContent("Group 9001");
    expect(screen.getByTestId("tetra-dm-lane")).toHaveTextContent("Radio 55");
    expect(lane.getByTestId("tetra-block")).toHaveAccessibleName(/^Channel B · Group 9001/);
  });

  it("is in trunked mode while a cell is heard", () => {
    expect(isDirectMode(doc())).toBe(false);
  });
});

describe("retuning", () => {
  const monitor = (status: TetraStatus, tunedHz: number) => (
    <TetraMonitor
      instanceId="i-1"
      poll={{ status, stale: false }}
      running
      events={[]}
      tuning={null}
      tunedHz={tunedHz}
    />
  );
  const heard = () => screen.getByTestId("tetra-heard");
  const waiting = "Retuned, waiting for the cell.";

  it("says it waits for the cell until the new carrier was read", () => {
    const view = render(monitor(doc(), 439_987_500));
    view.rerender(monitor(doc(), 439_988_000));
    expect(heard()).not.toHaveTextContent(waiting);
    view.rerender(monitor(doc(), 439_612_500));
    expect(heard()).toHaveTextContent(waiting);
    act(() => vi.advanceTimersByTime(10));
    // What is left over from the old carrier does not end the wait.
    view.rerender(monitor(doc(), 439_612_500));
    expect(heard()).toHaveTextContent(waiting);
    act(() => vi.advanceTimersByTime(3000));
    const fresh = doc({ slots: [{ slot: 1, use: "control", last_seen_unix_ms: Date.now() }] });
    view.rerender(monitor(fresh, 439_612_500));
    expect(heard()).not.toHaveTextContent(waiting);
  });

  it("gives up waiting on a carrier that says nothing", () => {
    const view = render(monitor(doc(), 439_987_500));
    view.rerender(monitor(doc(), 439_612_500));
    act(() => vi.advanceTimersByTime(10));
    expect(heard()).toHaveTextContent(waiting);
    act(() => vi.advanceTimersByTime(8000));
    expect(heard()).not.toHaveTextContent(waiting);
  });
});
