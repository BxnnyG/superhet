import { describe, expect, it } from "vitest";
import {
  BAR_PINS_KEY,
  BAR_SLOTS,
  DEFAULT_PINS,
  barTabs,
  loadPins,
  savePins,
  togglePin,
} from "./barTabs";
import { INSPECTOR_TABS } from "./inspector";

const store = (value: string | null) => ({ getItem: () => value });

describe("loadPins", () => {
  it("falls back to the defaults for nothing, junk or an empty list", () => {
    expect(loadPins(store(null))).toEqual(DEFAULT_PINS);
    expect(loadPins(store("not json"))).toEqual(DEFAULT_PINS);
    expect(loadPins(store('{"a":1}'))).toEqual(DEFAULT_PINS);
    expect(loadPins(store("[]"))).toEqual(DEFAULT_PINS);
    expect(loadPins(store('["nope"]'))).toEqual(DEFAULT_PINS);
  });

  it("keeps known tabs once each and at most as many as the bar has slots", () => {
    expect(loadPins(store('["dab","dab","bogus","adsb"]'))).toEqual(["dab", "adsb"]);
    const all = JSON.stringify(INSPECTOR_TABS);
    expect(loadPins(store(all))).toHaveLength(BAR_SLOTS);
  });

  it("round-trips through savePins", () => {
    let saved = "";
    savePins(["adsb", "dab"], {
      setItem: (k, v) => {
        expect(k).toBe(BAR_PINS_KEY);
        saved = v;
      },
    });
    expect(loadPins(store(saved))).toEqual(["adsb", "dab"]);
  });
});

describe("barTabs", () => {
  it("shows the pins in tab order", () => {
    expect(barTabs(["decoders", "receiver"], INSPECTOR_TABS)).toEqual(["receiver", "decoders"]);
  });

  it("replaces pins the role cannot see so the bar keeps its size", () => {
    const guest = INSPECTOR_TABS.filter((t) => t !== "bookmarks" && t !== "recordings");
    const tabs = barTabs(DEFAULT_PINS, guest);
    expect(tabs).toHaveLength(DEFAULT_PINS.length);
    expect(tabs).not.toContain("bookmarks");
  });
});

describe("togglePin", () => {
  it("pins and unpins", () => {
    expect(togglePin(["receiver"], "dab")).toEqual(["receiver", "dab"]);
    expect(togglePin(["receiver", "dab"], "dab")).toEqual(["receiver"]);
  });

  it("drops the oldest pin when the bar is full", () => {
    const next = togglePin(["receiver", "bookmarks", "scanner", "decoders"], "dab");
    expect(next).toEqual(["bookmarks", "scanner", "decoders", "dab"]);
  });

  it("keeps the last pin", () => {
    expect(togglePin(["receiver"], "receiver")).toEqual(["receiver"]);
  });
});
