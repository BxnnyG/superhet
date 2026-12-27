import { useContext, useEffect, useId, useRef, type ReactNode } from "react";
import { HostDocumentContext } from "../workspace/hostDocument";
import { createPortal } from "react-dom";
import { cn } from "./cn";
import { IconButton } from "./IconButton";
import { CloseIcon } from "./icons";

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

interface Props {
  title: string;
  onClose: () => void;
  /** `lg` for dialogs with lists or tables (default `sm`). */
  size?: "sm" | "lg";
  children: ReactNode;
}

/** Modal dialog: backdrop click and Esc close it, Tab is trapped, focus returns on close. */
export function Dialog({ title, onClose, size = "sm", children }: Props) {
  // A dialog opened from a panel in its own window belongs to that window.
  const doc = useContext(HostDocumentContext) ?? document;
  const titleId = useId();
  const panelRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  useEffect(() => {
    onCloseRef.current = onClose;
  });

  useEffect(() => {
    const panel = panelRef.current;
    const previous = doc.activeElement as HTMLElement | null;
    const first = panel?.querySelector<HTMLElement>("input, textarea, select");
    (first ?? panel)?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (e.key !== "Tab" || !panel) return;
      const items = [...panel.querySelectorAll<HTMLElement>(FOCUSABLE)];
      const head = items[0];
      const tail = items[items.length - 1];
      if (!head || !tail) return;
      if (e.shiftKey && doc.activeElement === head) {
        e.preventDefault();
        tail.focus();
      } else if (!e.shiftKey && doc.activeElement === tail) {
        e.preventDefault();
        head.focus();
      }
    };
    doc.addEventListener("keydown", onKey);
    return () => {
      doc.removeEventListener("keydown", onKey);
      previous?.focus();
    };
  }, [doc]);

  return createPortal(
    <div
      className="fixed inset-0 z-[60] flex justify-center overflow-y-auto bg-overlay p-4"
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className={cn(
          "mt-auto flex h-fit w-full flex-col gap-4 rounded-xl border sm:mb-auto border-border bg-surface-1 p-5 shadow-pop outline-none",
          size === "lg" ? "max-w-2xl" : "max-w-sm",
        )}
      >
        <div className="flex items-center justify-between gap-2">
          <h2 id={titleId} className="text-base font-semibold tracking-tight">
            {title}
          </h2>
          <IconButton label="Close" size="sm" onClick={onClose}>
            <CloseIcon />
          </IconButton>
        </div>
        {children}
      </div>
    </div>,
    doc.body,
  );
}
