// The decoder dock: one tab per docked-home panel (also the floating and popped-out ones) and the
// slot for the active docked panel. From 900 px its size is stable and resizable; below it takes
// the height of its content, as a plain part of the page.

import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { SHELL_QUERY, useMediaQuery } from "../shell/useMediaQuery";
import { PlainButton, cn } from "../ui";
import { useWorkspace } from "./context";
import { FloatIcon, WindowIcon } from "./icons";
import { PanelControls } from "./PanelControls";
import { ResizeHandle } from "./ResizeHandle";
import { dockPanels, type PanelInfo, type PanelTone } from "./store";

/** The spectrum and waterfall keep at least this much. */
const SPECTRUM_MIN_HEIGHT = 240;
const SPECTRUM_MIN_WIDTH = 360;
const DOCK_MIN_HEIGHT = 160;
const DOCK_MIN_WIDTH = 320;
const FLASH_MS = 2500;

const DOT: Record<PanelTone, string> = {
  success: "bg-success",
  warn: "bg-warn",
  danger: "bg-danger",
  neutral: "bg-fg-subtle",
};

export const dockHeightCss = (px: number | string): string =>
  `clamp(${DOCK_MIN_HEIGHT}px, ${typeof px === "number" ? `${px}px` : px}, calc(100% - ${SPECTRUM_MIN_HEIGHT}px))`;
export const dockWidthCss = (px: number | string): string =>
  `clamp(${DOCK_MIN_WIDTH}px, ${typeof px === "number" ? `${px}px` : px}, calc(100% - ${SPECTRUM_MIN_WIDTH}px))`;

/** Marks a tab for a moment when its counter grows. */
function useFlash(count: number | undefined): boolean {
  const [seen, setSeen] = useState(count);
  const [flash, setFlash] = useState(false);
  if (count !== seen) {
    setSeen(count);
    if (count !== undefined && seen !== undefined && count > seen) setFlash(true);
  }
  useEffect(() => {
    if (!flash) return;
    const t = setTimeout(() => setFlash(false), FLASH_MS);
    return () => clearTimeout(t);
  }, [flash, count]);
  return flash;
}

function Tab({ info, selected }: { info: PanelInfo; selected: boolean }) {
  const [store] = useWorkspace();
  const place = store.place(info.id);
  const flash = useFlash(info.tab.activity);
  return (
    <PlainButton
      role="tab"
      aria-selected={selected}
      data-panel-tab={info.id}
      data-place={place}
      data-active={flash || undefined}
      onClick={() => store.reveal(info.id)}
      className={cn(
        "focus-ring inline-flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-sm whitespace-nowrap max-phone:min-h-11",
        selected ? "bg-accent-soft font-semibold text-fg" : "text-fg-muted hover:bg-surface-2",
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          "size-2 rounded-full",
          DOT[info.tab.tone ?? "neutral"],
          flash && "animate-pulse ring-2 ring-success/40",
        )}
      />
      {info.tab.label}
      {info.tab.detail !== undefined && (
        <span className="num text-xs font-normal text-fg-subtle">{info.tab.detail}</span>
      )}
      {flash && <span className="sr-only">(new data)</span>}
      {place === "float" && (
        <span title="Floating">
          <FloatIcon />
          <span className="sr-only">floating</span>
        </span>
      )}
      {place === "window" && (
        <span title="In its own window">
          <WindowIcon />
          <span className="sr-only">in its own window</span>
        </span>
      )}
    </PlainButton>
  );
}

export function DockArea() {
  const [store, snap] = useWorkspace();
  const wide = useMediaQuery(SHELL_QUERY);
  const root = useRef<HTMLDivElement>(null);
  const slot = useCallback((el: HTMLElement | null) => store.setDockSlot(el), [store]);
  const panels = dockPanels(snap);
  if (panels.length === 0) return null;
  const activeId = store.dockActive();
  const active = panels.find((p) => p.id === activeId);
  const side = wide && snap.layout.preset === "side";
  // Nothing to size when every panel floats, or the one shown is collapsed to its header.
  const sized = wide && active !== undefined && (side || !active.compact);
  const share =
    snap.layout.preset === "focus" ? "68%" : snap.layout.preset === "side" ? "50%" : "42%";
  const style: CSSProperties | undefined = !sized
    ? undefined
    : side
      ? { width: dockWidthCss(snap.layout.dockWidth ?? share) }
      : { height: dockHeightCss(snap.layout.dockHeight ?? share) };
  const column = () => root.current?.parentElement?.getBoundingClientRect();
  return (
    <div
      ref={root}
      data-testid="dock-area"
      style={style}
      className={cn(
        "relative flex min-h-0 shrink-0 flex-col bg-surface-1",
        side ? "border-l border-border" : "border-t border-border",
        !wide && active?.narrowClass,
      )}
    >
      {sized && (
        <ResizeHandle
          key={side ? "x" : "y"}
          label={side ? "Decoder dock width" : "Decoder dock height"}
          axis={side ? "x" : "y"}
          target={() => root.current}
          min={side ? DOCK_MIN_WIDTH : DOCK_MIN_HEIGHT}
          max={() =>
            side
              ? (column()?.width ?? 0) - SPECTRUM_MIN_WIDTH
              : (column()?.height ?? 0) - SPECTRUM_MIN_HEIGHT
          }
          apply={(el, px) => {
            if (side) el.style.width = dockWidthCss(px);
            else el.style.height = dockHeightCss(px);
          }}
          commit={(px) => store.setSizes(side ? { dockWidth: px } : { dockHeight: px })}
          className={cn("absolute", side ? "inset-y-0 -left-0.5" : "inset-x-0 -top-0.5")}
        />
      )}
      {(wide || panels.length > 1) && (
        <div className="flex shrink-0 items-center gap-1 border-b border-border px-2 py-1">
          <div
            role="tablist"
            aria-label="Decoders"
            className="no-scrollbar flex min-w-0 flex-1 gap-1 overflow-x-auto"
            onKeyDown={(e) => {
              if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
              e.preventDefault();
              e.stopPropagation();
              const tabs = [...e.currentTarget.querySelectorAll<HTMLElement>("[role=tab]")];
              const at = tabs.indexOf(e.target as HTMLElement);
              const next =
                tabs[(at + (e.key === "ArrowRight" ? 1 : -1) + tabs.length) % tabs.length];
              next?.focus();
              next?.click();
            }}
          >
            {panels.map((p) => (
              <Tab key={p.id} info={p} selected={p.id === activeId} />
            ))}
          </div>
          {active !== undefined && <PanelControls id={active.id} />}
        </div>
      )}
      <div ref={slot} className="flex min-h-0 flex-1 flex-col" />
    </div>
  );
}
