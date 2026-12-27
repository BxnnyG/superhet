import { describe, expect, it } from "vitest";
import {
  DEFAULT_LAYOUT,
  LAYOUT_STORAGE_KEY,
  localLayoutStorage,
  parseLayout,
  serializeLayout,
  type Layout,
} from "./persist";

const layout: Layout = {
  preset: "side",
  dockHeight: 300,
  dockWidth: 500,
  inspectorWidth: 420,
  panels: {
    a: { place: "float", back: "float", rect: { x: 1, y: 2, w: 600, h: 400 }, win: null },
    b: { place: "window", back: "dock", rect: null, win: { w: 800, h: 500 } },
  },
};

describe("remembered layout", () => {
  it("survives a round trip through localStorage", () => {
    localStorage.clear();
    localLayoutStorage.save(serializeLayout(layout));
    expect(localStorage.getItem(LAYOUT_STORAGE_KEY)).toContain('"version":1');
    expect(parseLayout(localLayoutStorage.load())).toEqual(layout);
  });

  it.each([null, "", "{", "42", "[]", '{"version":99,"preset":"side"}'])(
    "falls back to the default for %j",
    (raw) => {
      expect(parseLayout(raw)).toEqual(DEFAULT_LAYOUT);
    },
  );

  it("drops broken fields and keeps the rest", () => {
    const parsed = parseLayout(
      JSON.stringify({
        version: 1,
        preset: "nope",
        dockHeight: -5,
        dockWidth: "wide",
        inspectorWidth: 400,
        panels: {
          good: { place: "float", rect: { x: 0, y: 0, w: 1, h: 1 } },
          badPlace: { place: "moon" },
          badRect: { place: "dock", rect: { x: "a" }, win: { w: 1 } },
          junk: 7,
        },
      }),
    );
    expect(parsed.preset).toBe("standard");
    expect(parsed.dockHeight).toBeNull();
    expect(parsed.dockWidth).toBeNull();
    expect(parsed.inspectorWidth).toBe(400);
    expect(Object.keys(parsed.panels)).toEqual(["good", "badRect"]);
    expect(parsed.panels.good?.rect).toEqual({ x: 0, y: 0, w: 320, h: 180 });
    expect(parsed.panels.badRect).toEqual({ place: "dock", back: "dock", rect: null, win: null });
  });
});
