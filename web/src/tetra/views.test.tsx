import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { FULL_ACCESS, readOnlyOnDevice, type Permissions } from "../auth/permissions";
import type { DeviceState } from "../spectrum/api";
import { vfo } from "../shell/fixtures";
import { TetraMonitor, type TetraTab, type TetraTuning } from "./TetraMonitor";
import { sortRows } from "./TetraViews";
import { ago, callFacts, loadLabel, parseCall, parseStatus } from "./model";
import { tuneBlockReason } from "../vfo/tuneBlock";

const NOW = Date.now();

const doc = (over: Record<string, unknown> = {}) =>
  parseStatus({
    status: {
      signal: { sync: true, offset_hz: -120, sync_since_unix_ms: NOW - 65_000, burst_rate: 70 },
      cell: {
        mcc: 262,
        mnc: 42,
        cc: 1,
        la: 1,
        dl_hz: 392_012_500,
        ul_hz: 382_012_500,
        encryption: "none",
        services: ["voice", "circuit-mode-data"],
        encryption_modes: [2],
        cck_id: 3,
        load: 2,
      },
      neighbours: [
        { dl_hz: 392_050_000, la: 9, last_seen_unix_ms: NOW },
        {
          dl_hz: 392_037_500,
          ul_hz: 382_037_500,
          mcc: 262,
          mnc: 42,
          la: 2,
          cell_id: 4,
          load: 1,
          synced: true,
          last_seen_unix_ms: NOW - 120_000,
        },
      ],
      slots: [{ slot: 2, use: "traffic", last_seen_unix_ms: NOW }],
      channels: [{ dl_hz: 392_012_500, ssi: 9001, usage: 5, slots: [2], count: 3 }],
      ssis: [
        {
          ssi: 9001,
          kind: "group",
          calls: 2,
          messages: 1,
          partner: 2630001,
          last: "call",
          last_heard_unix_ms: NOW - 10_000,
        },
      ],
      pdus: [{ name: "D-TX CEASED", count: 4 }],
      now: [
        {
          call: "1-77",
          dst: 9001,
          encrypted: false,
          slots: [2],
          call_type: "group",
          priority: 15,
          carrier_hz: 392_012_500,
          tx_grant: 3,
          tx_request_allowed: false,
        },
      ],
      calls: 2,
      messages: 1,
      ...over,
    },
  });

const TAB_NAME: Record<TetraTab, RegExp> = {
  calls: /^Calls/,
  neighbours: /^Neighbours/,
  groups: /^Groups/,
  cell: /^Cell/,
  messages: /^Messages/,
};

function show(tab: TetraTab, tuning: TetraTuning | null = null, status = doc()) {
  const view = render(
    <TetraMonitor
      instanceId="i-1"
      poll={{ status, stale: false }}
      running
      events={[]}
      tuning={tuning}
    />,
  );
  fireEvent.click(screen.getByRole("radio", { name: TAB_NAME[tab] }));
  return view;
}

describe("TETRA details model", () => {
  it("reads the new members and leaves an old document unknown", () => {
    const status = doc();
    expect(status.cell).toMatchObject({ ulHz: 382_012_500, load: 2, cckId: 3 });
    expect(status.signal).toMatchObject({ burstRate: 70, slot: null });
    expect(status.neighbours[1]).toMatchObject({ cellId: 4, synced: true, ulHz: 382_037_500 });
    const old = parseStatus({
      status: {
        signal: { sync: true },
        cell: { mcc: 1, mnc: 2 },
        neighbours: [{ dl_hz: 5 }],
      },
    });
    expect(old.cell).toMatchObject({ load: null, cckId: null, encryptionModes: [] });
    expect(old.neighbours[0]).toMatchObject({ lastSeenMs: null, load: null, synced: null });
    expect([old.slots, old.channels, old.ssis, old.pdus]).toEqual([[], [], [], []]);
  });

  it("names what is certain and omits what is unknown", () => {
    const call = doc().now[0];
    if (call === undefined) throw new Error("fixture");
    expect(callFacts(call)).toEqual([
      ["Call type", "group call"],
      ["Priority", "15 (emergency)"],
      ["Transmission grant", "granted to another"],
      ["Transmit requests", "not allowed"],
      ["Carrier", "392.0125 MHz"],
      ["Timeslots", "2"],
    ]);
    const bare = parseCall({ call: "x" });
    expect(bare && callFacts(bare)).toEqual([]);
    expect([loadLabel(0), loadLabel(3), loadLabel(null)]).toEqual([null, "high", null]);
    expect([ago(null, NOW), ago(NOW, NOW), ago(NOW - 90_000, NOW)]).toEqual([
      "—",
      "now",
      "1 min ago",
    ]);
  });

  it("sorts with unknown values last in both directions", () => {
    const rows = [null, 3, 1];
    expect(sortRows(rows, (v) => v, true)).toEqual([1, 3, null]);
    expect(sortRows(rows, (v) => v, false)).toEqual([3, 1, null]);
  });
});

describe("TETRA tabs", () => {
  it("shows the cell card with its services, allocations and the signalling seen", () => {
    show("cell");
    const card = screen.getByTestId("tetra-cell-card");
    for (const text of [
      "262/42",
      "382.0125 MHz",
      "medium",
      "70 /s",
      "-120 Hz",
      /1 min 0\d s/,
      "circuit mode data",
      "D-TX CEASED",
      "TS2 In use",
    ]) {
      expect(card).toHaveTextContent(text);
    }
    expect(screen.getByRole("table", { name: "Channel allocations" })).toHaveTextContent("9001");
  });

  it("lists neighbours sortable and tunes to one", () => {
    const onTune = vi.fn();
    show("neighbours", { freqHz: 392_012_500, blocked: () => null, onTune });
    const table = screen.getByRole("table", { name: "Neighbour cells" });
    const carriers = () =>
      within(table)
        .getAllByRole("row")
        .slice(1)
        .map((row) => row.firstChild?.textContent);
    expect(carriers()).toEqual(["392.0375", "392.050"]);
    fireEvent.click(within(table).getByRole("button", { name: /DL MHz/ }));
    expect(carriers()).toEqual(["392.050", "392.0375"]);
    expect(table).toHaveTextContent("2 min ago");
    fireEvent.click(within(table).getByRole("button", { name: "Tune to 392.0375 MHz" }));
    expect(onTune).toHaveBeenCalledWith(392_037_500);
  });

  it("says why a neighbour cannot be tuned, also without a receiver", () => {
    const { unmount } = show("neighbours", {
      freqHz: 392_037_500,
      blocked: () => "Locked by you: outside the tuned window",
      onTune: vi.fn(),
    });
    expect(screen.getByText("Locked by you: outside the tuned window")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tune to 392.050 MHz" })).toBeDisabled();
    expect(screen.getByText("tuned")).toBeInTheDocument();
    unmount();
    show("neighbours");
    expect(screen.getByRole("button", { name: "Tune to 392.050 MHz" })).toBeDisabled();
    expect(screen.getByText("No receiver to tune here")).toBeInTheDocument();
  });

  it("shows the groups and radios", () => {
    show("groups");
    const table = screen.getByRole("table", { name: "Groups and radios" });
    for (const text of ["9001", "group", "2 calls · 1 msg", "2630001", /1\d s ago/]) {
      expect(table).toHaveTextContent(text);
    }
  });

  it("says when there is nothing yet", () => {
    const empty = parseStatus({ status: {} });
    for (const tab of ["calls", "neighbours", "groups", "cell", "messages"] as const) {
      const { unmount } = show(tab, null, empty);
      expect(screen.getByTestId(`tetra-view-${tab}`).textContent).toMatch(/No |yet/);
      unmount();
    }
  });
});

describe("tuning to a carrier", () => {
  const device = {
    window: { startHz: 391_000_000, endHz: 393_000_000 },
    locks: [],
  } as unknown as DeviceState;
  const locked = {
    ...device,
    locks: [{ kind: "recording", id: "r", sinceMs: 0 }],
  } as DeviceState;
  const listener: Permissions = { ...FULL_ACCESS, canTune: false };

  it("respects the lock, the role and the receiver's owner", () => {
    const mine = vfo(1);
    expect(tuneBlockReason(FULL_ACCESS, mine, device, 392_000_000)).toBeNull();
    expect(tuneBlockReason(FULL_ACCESS, mine, device, 400_000_000)).toBeNull();
    // Inside the window only the receiver moves: a lock is no obstacle.
    expect(tuneBlockReason(FULL_ACCESS, mine, locked, 392_000_000)).toBeNull();
    expect(tuneBlockReason(FULL_ACCESS, mine, locked, 400_000_000)).toContain("Locked by");
    expect(tuneBlockReason(listener, mine, device, 400_000_000)).toContain("Operators");
    expect(tuneBlockReason(readOnlyOnDevice(FULL_ACCESS), mine, device, 392_000_000)).toContain(
      "read-only",
    );
  });
});
