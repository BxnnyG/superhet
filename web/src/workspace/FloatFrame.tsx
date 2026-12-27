// A floating panel: title bar (drag, status, window buttons), body slot, resize corner. Position
// and size are written to the element while dragging and committed to the store on release.

import { useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { cn } from "../ui";
import { WorkspaceContext } from "./context";
import { clampRect, moveRect, resizeRect, type Rect, type Size } from "./geometry";
import { PanelControls, type KeyMode } from "./PanelControls";
import type { PanelInfo } from "./store";

const viewport = (): Size => ({ w: window.innerWidth, h: window.innerHeight });

const KEY_STEP = 20;
const ARROWS: Record<string, readonly [number, number]> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

export function TitleText({ info }: { info: PanelInfo }) {
  return (
    <>
      <h2 className="truncate text-sm font-semibold">{info.title}</h2>
      <span className="num ml-auto min-w-0 truncate text-xs text-fg-muted">{info.status}</span>
    </>
  );
}

interface Props {
  info: PanelInfo;
  z: number;
  bodyRef: (el: HTMLDivElement | null) => void;
  children?: ReactNode;
}

export function FloatFrame({ info, z, bodyRef }: Props) {
  const store = useContext(WorkspaceContext);
  const id = info.id;
  const rect = clampRect(store.rect(id, viewport()), viewport());
  const frame = useRef<HTMLDivElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const [keyMode, setKeyMode] = useState<KeyMode | null>(null);

  const paint = (r: Rect) => {
    const el = frame.current;
    if (el === null) return;
    el.style.left = `${r.x}px`;
    el.style.top = `${r.y}px`;
    el.style.width = `${r.w}px`;
    el.style.height = `${r.h}px`;
  };

  const drag = (e: React.PointerEvent<HTMLElement>, mode: KeyMode) => {
    if (e.button !== 0 || (e.target as Element).closest("button, a, input, [role=dialog]")) return;
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const from = { x: e.clientX, y: e.clientY };
    let next = rect;
    const move = (ev: PointerEvent) => {
      const step = mode === "move" ? moveRect : resizeRect;
      next = step(rect, ev.clientX - from.x, ev.clientY - from.y, viewport());
      paint(next);
    };
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      if (next !== rect) store.setRect(id, next);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  };

  // Native listeners: the panel's content is a React portal, its events do not bubble through here.
  useEffect(() => {
    const el = frame.current;
    if (el === null) return;
    const raise = () => store.raise(id);
    const enter = (e: FocusEvent) => {
      const from = e.relatedTarget;
      if (from instanceof HTMLElement && !el.contains(from)) opener.current = from;
      raise();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const t = e.target as HTMLElement;
      if (t.closest("input, textarea, select") || el.querySelector("[role=dialog]")) return;
      const back = opener.current;
      if (back?.isConnected) back.focus();
      else (document.activeElement as HTMLElement | null)?.blur();
    };
    el.addEventListener("pointerdown", raise, true);
    el.addEventListener("focusin", enter);
    el.addEventListener("keydown", key);
    return () => {
      el.removeEventListener("pointerdown", raise, true);
      el.removeEventListener("focusin", enter);
      el.removeEventListener("keydown", key);
    };
  }, [store, id]);

  const titleRef = useRef<HTMLElement>(null);
  const startKeys = (mode: KeyMode) => {
    setKeyMode(mode);
    titleRef.current?.focus();
  };

  return (
    <div
      ref={frame}
      role="group"
      aria-label={`${info.title} (floating)`}
      data-testid={`float-${id}`}
      data-panel={id}
      className="fixed flex flex-col rounded-lg border border-border-strong bg-surface-1 text-fg shadow-pop"
      style={{ left: rect.x, top: rect.y, width: rect.w, height: rect.h, zIndex: 20 + z }}
    >
      <header
        ref={titleRef}
        tabIndex={-1}
        data-testid="float-title"
        className="focus-ring flex h-10 shrink-0 cursor-move touch-none items-center gap-2 rounded-t-lg border-b border-border bg-surface-2 pr-1 pl-3 select-none"
        onPointerDown={(e) => drag(e, "move")}
        // Blur bubbles: only leaving the title bar itself ends the mode.
        onBlur={(e) => {
          if (e.target === e.currentTarget) setKeyMode(null);
        }}
        onKeyDown={(e) => {
          if (keyMode === null) return;
          if (e.key === "Enter" || e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            setKeyMode(null);
            return;
          }
          const dir = ARROWS[e.key];
          if (dir === undefined) return;
          e.preventDefault();
          const by = e.shiftKey ? KEY_STEP * 5 : KEY_STEP;
          const step = keyMode === "move" ? moveRect : resizeRect;
          store.setRect(id, step(rect, dir[0] * by, dir[1] * by, viewport()));
        }}
      >
        <TitleText info={info} />
        <PanelControls id={id} onKeyMode={startKeys} />
      </header>
      {keyMode !== null && (
        <p role="status" className="shrink-0 bg-accent-soft px-3 py-1 text-xs">
          {keyMode === "move" ? "Move" : "Resize"} with the arrow keys (Shift: faster). Enter or
          Escape ends it.
        </p>
      )}
      <div ref={bodyRef} className="flex min-h-0 flex-1 flex-col overflow-hidden" />
      <div
        aria-hidden="true"
        data-testid="float-resize"
        onPointerDown={(e) => drag(e, "resize")}
        className={cn(
          "absolute right-0 bottom-0 z-10 size-4 cursor-nwse-resize touch-none rounded-br-lg",
          "border-r-2 border-b-2 border-fg-subtle",
        )}
      />
    </div>
  );
}
