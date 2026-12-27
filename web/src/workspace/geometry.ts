// Pure geometry of the floating panels, in CSS pixels of the viewport.

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Size {
  w: number;
  h: number;
}

/** Smallest floating panel that is still usable. */
export const MIN_PANEL: Size = { w: 320, h: 180 };
export const DEFAULT_PANEL: Size = { w: 760, h: 440 };

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

/**
 * The rectangle fitted into the viewport: never smaller than `min` (unless the viewport is), never
 * larger than the viewport and entirely inside it, so a panel can never be lost.
 */
export function clampRect(r: Rect, view: Size, min: Size = MIN_PANEL): Rect {
  const w = clamp(r.w, Math.min(min.w, view.w), view.w);
  const h = clamp(r.h, Math.min(min.h, view.h), view.h);
  return { x: clamp(r.x, 0, view.w - w), y: clamp(r.y, 0, view.h - h), w, h };
}

export function moveRect(r: Rect, dx: number, dy: number, view: Size): Rect {
  return clampRect({ ...r, x: r.x + dx, y: r.y + dy }, view);
}

/** Resize from the bottom right corner: the top left stays put, growth stops at the edges. */
export function resizeRect(r: Rect, dw: number, dh: number, view: Size): Rect {
  const at = clampRect(r, view);
  return clampRect(
    { ...at, w: Math.min(at.w + dw, view.w - at.x), h: Math.min(at.h + dh, view.h - at.y) },
    view,
  );
}

/** Where the n-th panel without a remembered place opens: centred, each a step lower right. */
export function defaultRect(n: number, view: Size, size: Size = DEFAULT_PANEL): Rect {
  const step = (n % 6) * 28;
  return clampRect(
    {
      x: Math.round((view.w - size.w) / 2) + step,
      y: Math.round((view.h - size.h) / 2) + step,
      ...size,
    },
    view,
  );
}
