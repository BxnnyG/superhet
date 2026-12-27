import { describe, expect, it } from "vitest";
import { MIN_PANEL, clampRect, defaultRect, moveRect, resizeRect } from "./geometry";

const view = { w: 1440, h: 900 };
const rect = { x: 100, y: 100, w: 600, h: 400 };

describe("panel geometry", () => {
  it("keeps a panel entirely inside the viewport", () => {
    expect(clampRect({ x: -50, y: 2000, w: 600, h: 400 }, view)).toEqual({
      x: 0,
      y: 500,
      w: 600,
      h: 400,
    });
    // A panel remembered on a larger screen shrinks to the small one.
    expect(clampRect({ x: 900, y: 500, w: 1200, h: 800 }, { w: 1000, h: 600 })).toEqual({
      x: 0,
      y: 0,
      w: 1000,
      h: 600,
    });
  });

  it("respects the minimum size unless the viewport is smaller", () => {
    expect(clampRect({ x: 0, y: 0, w: 1, h: 1 }, view)).toMatchObject(MIN_PANEL);
    expect(clampRect(rect, { w: 200, h: 100 })).toEqual({ x: 0, y: 0, w: 200, h: 100 });
  });

  it("moves and resizes within the edges", () => {
    expect(moveRect(rect, 20, -20, view)).toEqual({ ...rect, x: 120, y: 80 });
    expect(moveRect(rect, 5000, 5000, view)).toEqual({ ...rect, x: 840, y: 500 });
    expect(resizeRect(rect, 100, 50, view)).toEqual({ ...rect, w: 700, h: 450 });
    // Growing stops at the edge; the top left corner stays.
    expect(resizeRect(rect, 5000, 5000, view)).toEqual({ x: 100, y: 100, w: 1340, h: 800 });
    expect(resizeRect(rect, -5000, -5000, view)).toEqual({ x: 100, y: 100, ...MIN_PANEL });
  });

  it("cascades new panels inside the viewport", () => {
    const a = defaultRect(0, view);
    const b = defaultRect(1, view);
    expect(b.x - a.x).toBe(28);
    expect(b.y - a.y).toBe(28);
    expect(defaultRect(3, { w: 400, h: 300 })).toEqual({ x: 0, y: 0, w: 400, h: 300 });
  });
});
