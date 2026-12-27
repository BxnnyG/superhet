import { fireEvent, render, screen, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import type { RdsState } from "../audio/rds";
import { parseRdsDetail } from "../audio/rdsDetail";
import { broadcastCountry } from "../broadcast/country";
import { RdsDetails } from "./RdsDetails";

const wire = {
  v: 1,
  type: "rds_detail",
  vfo: 1,
  di: { stereo: true, compressed: false },
  ecc: "E0",
  language: 8,
  pin: { day: 24, hour: 20, minute: 15 },
  ptyn: "Football",
  clock: { unix_s: 1_798_193_700, offset_min: 60, age_s: 180 },
  af: [
    {
      tuned_khz: 98_400,
      method_b: true,
      entries: [{ khz: 89_100 }, { khz: 100_300, regional: true }],
    },
    { tuned_khz: 101_100, method_b: true, entries: [{ khz: 104_200 }] },
  ],
  eon: [
    {
      pi: "D3C5",
      ps: "OTHER ON",
      pty: 1,
      ta: true,
      af_khz: [90_100],
      mapped_khz: [
        [98_400, 102_300],
        [101_100, 103_000],
      ],
    },
  ],
  rt_plus: {
    running: true,
    tags: [
      { content: 4, text: "Kraftwerk" },
      { content: 1, text: "Autobahn" },
    ],
  },
  oda: [{ group: "11A", aid: "4BD7" }],
  groups: [
    { group: "0A", count: 75 },
    { group: "2A", count: 25 },
  ],
  blocks: { good: 390, bad: 10, corrected: 4 },
};

const state: RdsState = {
  synced: true,
  pi: "D3C2",
  pty: 10,
  tp: true,
  ta: false,
  ms: true,
  ps: "SUPERHET",
  rt: "Now: Kraftwerk - Autobahn",
  bler: 3,
  quality: 97,
  detail: parseRdsDetail(wire)?.detail as NonNullable<RdsState["detail"]>,
};

test("every field of the extended message is shown", () => {
  render(<RdsDetails rds={state} freqHz={98_400_000} deemphasis="50us" />);
  const text = screen.getByTestId("rds-details").textContent ?? "";
  for (const expected of [
    "Title",
    "Autobahn",
    "Artist",
    "Kraftwerk",
    "Germany",
    "E0",
    "German",
    "Football",
    "Traffic programme, Music, Stereo",
    "2026-12-25 11:15 (UTC+01:00), received 3 min ago",
    "day 24, 20:15",
    "For the transmitter on 101.1 MHz",
    "regional",
    "OTHER ON",
    "PI D3C5",
    "102.3 MHz",
    "90.1 MHz",
    "400 since tuning, 2.5 % failed, 1.0 % corrected",
    "0A 75 % · 2A 25 %",
    "RadioText Plus (4BD7 in 11A)",
  ]) {
    expect(text).toContain(expected);
  }
  // The mapping of the other transmitter does not apply here.
  expect(text).not.toContain("103.0 MHz");
  expect(screen.queryByRole("button", { name: /Tune/ })).not.toBeInTheDocument();
});

test("alternative and other network frequencies can be tuned", () => {
  const onTune = vi.fn();
  render(<RdsDetails rds={state} freqHz={98_400_000} deemphasis="50us" onTune={onTune} />);
  fireEvent.click(screen.getByRole("button", { name: "Tune 89.1 MHz" }));
  expect(onTune).toHaveBeenLastCalledWith(89_100_000);
  const other = screen.getByRole("list", { name: "Frequencies of OTHER ON" });
  fireEvent.click(within(other).getByRole("button", { name: "Tune 102.3 MHz" }));
  expect(onTune).toHaveBeenLastCalledWith(102_300_000);
});

test("without the extended message the basic facts remain", () => {
  const basic: RdsState = { ...state };
  delete basic.detail;
  render(<RdsDetails rds={basic} freqHz={98_400_000} deemphasis="50us" />);
  const text = screen.getByTestId("rds-details").textContent ?? "";
  expect(text).toContain("D3C2");
  // The PI alone does not name a country.
  expect(text).not.toContain("Germany");
});

test("only rds_detail messages of version 1 parse, every field optional", () => {
  expect(parseRdsDetail({ v: 1, type: "rds", vfo: 1 })).toBeNull();
  expect(parseRdsDetail({ v: 2, type: "rds_detail", vfo: 1 })).toBeNull();
  const empty = parseRdsDetail({ v: 1, type: "rds_detail", vfo: 2 });
  expect(empty?.detail.af).toEqual([]);
  expect(empty?.detail.clock).toBeNull();
});

test("country needs both the code and the identifier", () => {
  expect(broadcastCountry("E0", "D3C2")).toBe("Germany");
  expect(broadcastCountry("e1", "C201")).toBe("United Kingdom");
  expect(broadcastCountry(null, "D3C2")).toBeNull();
  expect(broadcastCountry("A0", "D3C2")).toBeNull();
  expect(broadcastCountry("E0", "0000")).toBeNull();
});

test("a method A list carries no transmitter label", () => {
  const detail = parseRdsDetail({
    ...wire,
    af: [{ tuned_khz: 98_400, method_b: false, entries: [{ khz: 98_400 }, { khz: 89_100 }] }],
    eon: [],
  })?.detail as NonNullable<RdsState["detail"]>;
  render(<RdsDetails rds={{ ...state, detail }} freqHz={90_000_000} deemphasis="50us" />);
  expect(screen.getByTestId("rds-details").textContent).not.toContain("For the transmitter");
});

test("a frequency that cannot be tuned says why and does nothing", () => {
  const onTune = vi.fn();
  const blocked = (hz: number) => (hz === 89_100_000 ? "Tuning is locked" : null);
  render(
    <RdsDetails
      rds={state}
      freqHz={98_400_000}
      deemphasis="50us"
      onTune={onTune}
      blocked={blocked}
    />,
  );
  const button = screen.getByRole("button", { name: "Tune 89.1 MHz" });
  expect(button).toBeDisabled();
  expect(button).toHaveAttribute("title", "Tuning is locked");
  fireEvent.click(button);
  expect(onTune).not.toHaveBeenCalled();
});
