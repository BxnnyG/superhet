// Applies the keyboard shortcuts (see shortcuts.ts) to the receiver. One window listener for the
// app's lifetime; it reads the latest receiver state through a ref.

import { useContext, useEffect, useRef } from "react";
import { WorkspaceContext } from "../workspace/context";
import type { AudioController } from "../audio/controller";
import { toasts } from "../ui";
import type { VfoController } from "../vfo/controller";
import type { AutoSquelch } from "../vfo/autoSquelch";
import { comfortSupported, toggleComfort } from "../vfo/comfort";
import { stepFor, stepFrequency, type StepChoice } from "../vfo/model";
import { ignoresShortcuts, shortcutFor, type ShortcutAction } from "./shortcuts";

export interface ShortcutContext {
  vfoCtl: Pick<VfoController, "getSnapshot" | "select" | "update" | "remove" | "create">;
  audio: Pick<AudioController, "getSnapshot" | "setListening" | "getRecentLevels">;
  autoSquelch: Pick<AutoSquelch, "toggle">;
  step: StepChoice;
  zoom: (factor: number) => void;
  resetZoom: () => void;
  /** Create a VFO at this frequency (the display centre for the N key). */
  createVfoAt: (hz: number | null) => void;
  centerHz: number | null;
  startBookmark: () => void;
  /** Save the replay of every receiver (absent unless the role may record). */
  saveReplayAll?: () => void;
  openHelp: () => void;
  toggleInspector: () => void;
  /** Open the typed-entry field of the active VFO's frequency readout. */
  focusFrequency: () => void;
  /** Open the command palette (the `/` key). */
  openPalette: () => void;
  /** Open or close the command palette (Ctrl/Cmd+K, also while typing). */
  togglePalette: () => void;
  /**
   * Step the active VFO by channels when it sits on a plan channel and channel stepping is on;
   * false = not handled, step by frequency.
   */
  stepChannels?: (steps: number) => boolean;
  /** Scanner commands; absent for roles that cannot control it. */
  scan?: {
    toggle: () => "started" | "stopped" | "setup";
    togglePause: () => boolean;
    skipNow: () => boolean;
    lockoutHeld: () => boolean;
    /** Open the Scanner tab (nothing to repeat yet). */
    showTab: () => void;
  };
}

/** Run one shortcut; true when it did something (the caller then swallows the key event). */
export function runShortcut(action: ShortcutAction, ctx: ShortcutContext): boolean {
  const snap = ctx.vfoCtl.getSnapshot();
  const active = snap.vfos.find((v) => v.id === snap.selectedId) ?? null;
  switch (action.type) {
    case "step":
      if (!active) return false;
      if (ctx.stepChannels?.(action.steps)) return true;
      ctx.vfoCtl.update(active.id, {
        freqHz: stepFrequency(
          active.freqHz,
          stepFor(ctx.step, active.mode, active.freqHz),
          action.steps,
        ),
      });
      return true;
    case "vfo": {
      if (snap.vfos.length === 0) return false;
      const at = snap.vfos.findIndex((v) => v.id === snap.selectedId);
      const len = snap.vfos.length;
      const index = at < 0 ? (action.delta > 0 ? 0 : len - 1) : (at + action.delta + len) % len;
      const target = snap.vfos[index];
      if (target) ctx.vfoCtl.select(target.id);
      return true;
    }
    case "mode":
      if (!active) return false;
      // A mode change resets the bandwidth to the new mode's default, as in the dock.
      if (action.mode !== active.mode) {
        ctx.vfoCtl.update(active.id, { mode: action.mode, bandwidthHz: null });
      }
      return true;
    case "listen":
      if (!active) return false;
      ctx.audio.setListening(
        active.id,
        !(ctx.audio.getSnapshot().levels[active.id]?.listening ?? true),
      );
      return true;
    case "autoSquelch":
      if (!active) return false;
      ctx.autoSquelch.toggle(active, ctx.audio, (id, patch) => ctx.vfoCtl.update(id, patch));
      return true;
    case "comfort":
      if (!active || !comfortSupported(active.mode)) return false;
      ctx.vfoCtl.update(active.id, { comfort: toggleComfort(active.comfort, action.block) });
      return true;
    case "bookmark":
      ctx.startBookmark();
      return true;
    case "saveReplayAll":
      if (!ctx.saveReplayAll) return false;
      ctx.saveReplayAll();
      return true;
    case "zoom":
      ctx.zoom(action.factor);
      return true;
    case "zoomReset":
      ctx.resetZoom();
      return true;
    case "newVfo":
      ctx.createVfoAt(ctx.centerHz);
      return true;
    case "delete": {
      if (!active) return false;
      const gone = active;
      // `false`: the receiver belongs to somebody else and the controller already said so.
      if (ctx.vfoCtl.remove(gone.id) === false) return true;
      toasts.push({
        key: "vfo-removed",
        tone: "info",
        title: `VFO ${gone.id} removed`,
        action: {
          label: "Undo",
          onClick: () =>
            ctx.vfoCtl.create({
              freqHz: gone.freqHz,
              mode: gone.mode,
              bandwidthHz: gone.bandwidthHz,
              squelchDbfs: gone.squelchDbfs,
            }),
        },
      });
      return true;
    }
    case "help":
      ctx.openHelp();
      return true;
    case "inspector":
      ctx.toggleInspector();
      return true;
    case "vfoAt": {
      const target = snap.vfos[action.index];
      if (!target) return false;
      ctx.vfoCtl.select(target.id);
      return true;
    }
    case "focusFrequency":
      if (!active) return false;
      ctx.focusFrequency();
      return true;
    case "palette":
      ctx.openPalette();
      return true;
    case "scan": {
      const scan = ctx.scan;
      if (!scan) return false;
      if (action.command === "toggle") {
        if (scan.toggle() === "setup") scan.showTab();
        return true;
      }
      if (action.command === "pause") return scan.togglePause();
      if (action.command === "skip") return scan.skipNow();
      return scan.lockoutHeld();
    }
  }
}

/** Listen for the shortcuts on the window while mounted. */
export function useShortcuts(ctx: ShortcutContext): void {
  const workspace = useContext(WorkspaceContext);
  const ref = useRef(ctx);
  useEffect(() => {
    ref.current = ctx;
  });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      // Ctrl/Cmd+K works while typing, but not over another dialog (the palette itself is fine).
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
        if (!document.querySelector('[aria-modal="true"]:not([data-palette])')) {
          e.preventDefault();
          ref.current.togglePalette();
        }
        return;
      }
      const action = shortcutFor(e);
      if (!action || ignoresShortcuts(e.target)) return;
      // A held key must not save the same replay over and over.
      if (e.repeat && action.type === "saveReplayAll") return;
      if (!runShortcut(action, ref.current)) return;
      e.preventDefault();
      // These open something in the main window: go there.
      if (action.type === "help" || action.type === "palette") window.focus();
    };
    // Also in the own windows of panels.
    return workspace.onEachWindow((win) => {
      win.addEventListener("keydown", onKey);
      return () => win.removeEventListener("keydown", onKey);
    });
  }, [workspace]);
}
