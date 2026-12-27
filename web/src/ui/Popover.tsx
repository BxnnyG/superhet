import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { cn } from "./cn";

/**
 * Phones: a popover panel becomes a sheet at the bottom of the screen instead of a box hanging off
 * a small button (which would leave the screen or be clipped by a scrolling strip).
 */
export const PHONE_SHEET =
  "max-phone:fixed max-phone:inset-x-2 max-phone:top-auto max-phone:bottom-[calc(env(safe-area-inset-bottom)+0.5rem)] max-phone:z-[60] max-phone:mt-0 max-phone:max-h-[75dvh] max-phone:w-auto max-phone:max-w-none max-phone:overflow-y-auto max-phone:overscroll-contain";

interface TriggerProps {
  open: boolean;
  /** Spread onto the trigger button. */
  props: {
    "aria-expanded": boolean;
    "aria-haspopup": "dialog";
    "aria-controls": string | undefined;
    onClick: () => void;
  };
}

interface Props {
  /** Accessible name of the popover dialog. */
  label: string;
  trigger: (t: TriggerProps) => ReactNode;
  /** Content; a function receives `close` for items that dismiss the popover. */
  children: ReactNode | ((close: () => void) => ReactNode);
  align?: "start" | "end";
  className?: string;
  /** Classes of the panel (width, padding). */
  panelClassName?: string;
}

/** Anchored popover: closes on Escape or a click outside; content stays mounted only while open. */
export function Popover({
  label,
  trigger,
  children,
  align = "end",
  className,
  panelClassName,
}: Props) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const panelId = useId();

  useEffect(() => {
    if (!open) return;
    // The popover may sit in a panel that has its own window.
    const view = rootRef.current?.ownerDocument.defaultView ?? window;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onDown = (e: PointerEvent) => {
      // Not `instanceof Node`: another window has its own.
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    view.addEventListener("keydown", onKey);
    view.addEventListener("pointerdown", onDown);
    return () => {
      view.removeEventListener("keydown", onKey);
      view.removeEventListener("pointerdown", onDown);
    };
  }, [open]);

  return (
    <div ref={rootRef} className={cn("relative", className)}>
      {trigger({
        open,
        props: {
          "aria-expanded": open,
          "aria-haspopup": "dialog",
          "aria-controls": open ? panelId : undefined,
          onClick: () => setOpen((o) => !o),
        },
      })}
      {open && (
        <div
          id={panelId}
          role="dialog"
          aria-label={label}
          className={cn(
            "absolute top-full z-50 mt-2 max-h-[calc(100dvh-8rem)] w-80 max-w-[calc(100vw-1.5rem)] overflow-y-auto rounded-lg border border-border bg-surface-1 p-3 shadow-pop",
            align === "end" ? "right-0" : "left-0",
            PHONE_SHEET,
            panelClassName,
          )}
        >
          {typeof children === "function" ? children(() => setOpen(false)) : children}
        </div>
      )}
    </div>
  );
}
