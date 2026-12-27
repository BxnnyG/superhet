// A draggable edge that sizes its neighbour (dock height, dock width, inspector width). While it is
// dragged the size goes straight to the DOM; React hears about it on release.

import { useEffect, useRef } from "react";
import { cn } from "../ui";

const STEP = 16;

interface Props {
  label: string;
  /** `y`: the top edge of a bottom panel. `x`: the left edge of a right panel. */
  axis: "x" | "y";
  /** The element being sized. */
  target: () => HTMLElement | null;
  min: number;
  max: () => number;
  apply: (el: HTMLElement, px: number) => void;
  /** null = back to the default (double click, Home). */
  commit: (px: number | null) => void;
  className?: string;
}

export function ResizeHandle({ label, axis, target, min, max, apply, commit, className }: Props) {
  const drag = useRef<{ from: number; size: number; now: number } | null>(null);
  const self = useRef<HTMLDivElement>(null);
  const size = () => {
    const rect = target()?.getBoundingClientRect();
    return rect === undefined ? 0 : axis === "y" ? rect.height : rect.width;
  };
  // The value of the separator; written to the DOM, it changes while dragging.
  const report = (px: number) => self.current?.setAttribute("aria-valuenow", String(px));
  useEffect(() => {
    report(Math.round(size()));
  });
  const clamped = (px: number) => Math.round(Math.max(min, Math.min(px, Math.max(min, max()))));
  const set = (px: number) => {
    const el = target();
    if (el !== null) apply(el, px);
  };
  const done = () => {
    const d = drag.current;
    drag.current = null;
    if (d === null || d.now === d.size) return;
    commit(d.now);
  };
  return (
    <div
      ref={self}
      role="separator"
      aria-label={label}
      aria-orientation={axis === "y" ? "horizontal" : "vertical"}
      aria-valuemin={min}
      tabIndex={0}
      className={cn(
        "focus-ring z-10 shrink-0 touch-none bg-transparent select-none hover:bg-accent/40",
        axis === "y" ? "h-1.5 cursor-row-resize" : "w-1.5 cursor-col-resize",
        className,
      )}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        const from = axis === "y" ? e.clientY : e.clientX;
        const s = Math.round(size());
        drag.current = { from, size: s, now: s };
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (d === null) return;
        d.now = clamped(d.size + d.from - (axis === "y" ? e.clientY : e.clientX));
        set(d.now);
        report(d.now);
      }}
      onPointerUp={done}
      onPointerCancel={done}
      onDoubleClick={() => commit(null)}
      onKeyDown={(e) => {
        const grow = axis === "y" ? "ArrowUp" : "ArrowLeft";
        const shrink = axis === "y" ? "ArrowDown" : "ArrowRight";
        if (e.key === "Home") {
          e.preventDefault();
          commit(null);
          return;
        }
        if (e.key !== grow && e.key !== shrink) return;
        e.preventDefault();
        const next = clamped(size() + (e.key === grow ? STEP : -STEP));
        report(next);
        set(next);
        commit(next);
      }}
    />
  );
}
