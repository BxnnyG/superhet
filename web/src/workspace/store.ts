// The workspace state outside React's render cycles: which panels exist (declared by
// <WorkspacePanel>), where each one is, and the own windows. Dragging and resizing write to the
// DOM and only commit here on release, so they never re-render the app.

import { toasts } from "../ui";
import { DEFAULT_PANEL, defaultRect, type Rect, type Size } from "./geometry";
import {
  DEFAULT_LAYOUT,
  localLayoutStorage,
  parseLayout,
  serializeLayout,
  type Layout,
  type LayoutStorage,
  type PanelLayout,
  type Place,
  type Preset,
} from "./persist";
import { openPanelWindow, type PanelWindow } from "./popup";

export type PanelTone = "success" | "warn" | "danger" | "neutral";

/** What the dock's tab of a panel shows. */
export interface PanelTab {
  label: string;
  /** Second, quieter part, e.g. "VFO 2". */
  detail?: string;
  /** State dot. */
  tone?: PanelTone;
  /** A counter; the tab flashes when it grows. */
  activity?: number;
}

export interface PanelInfo {
  id: string;
  title: string;
  /** `dock`: a tab of the decoder dock. `screen`: rendered where declared (full-screen views). */
  home: "dock" | "screen";
  /** Where a panel nobody has moved yet appears. */
  defaultPlace: "dock" | "float";
  defaultSize: Size;
  order: number;
  tab: PanelTab;
  /** Classes of the dock on narrow screens, where it takes the height of its content. */
  narrowClass?: string;
  /** Live status text of the title bar (usePanel().setStatus). */
  status: string;
  /** Collapsed to its header: the dock takes only that height. */
  compact: boolean;
}

export interface WorkspaceSnapshot {
  layout: Layout;
  panels: ReadonlyMap<string, PanelInfo>;
  /** The dock tab chosen last. */
  dockTab: string | null;
  /** False below 900 px: floating panels are docked there. */
  floating: boolean;
  /** Ids of floating panels, bottom to top. */
  stack: readonly string[];
  /** Counts viewport changes, so floats are clamped again. */
  viewport: number;
}

export class WorkspaceStore {
  private readonly storage: LayoutStorage;
  private snapshot: WorkspaceSnapshot;
  private readonly listeners = new Set<() => void>();
  private readonly windows = new Map<string, PanelWindow>();
  private readonly windowListeners = new Map<
    (win: Window) => () => void,
    Map<Window, () => void>
  >();
  private slot: HTMLElement | null = null;

  constructor(storage: LayoutStorage = localLayoutStorage) {
    this.storage = storage;
    this.snapshot = {
      layout: parseLayout(storage.load()),
      panels: new Map(),
      dockTab: null,
      floating: true,
      stack: [],
      viewport: 0,
    };
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getSnapshot = (): WorkspaceSnapshot => this.snapshot;

  private set(patch: Partial<WorkspaceSnapshot>): void {
    this.snapshot = { ...this.snapshot, ...patch };
    for (const l of this.listeners) l();
  }

  private setLayout(patch: Partial<Layout>): void {
    const layout = { ...this.snapshot.layout, ...patch };
    this.storage.save(serializeLayout(layout));
    this.set({ layout });
  }

  // -- panels ----------------------------------------------------------------------------------

  /** Declare or update a panel; status and collapsed state survive updates. */
  declare(info: Omit<PanelInfo, "status" | "compact">): void {
    const old = this.snapshot.panels.get(info.id);
    const next = { status: old?.status ?? "", compact: old?.compact ?? false, ...info };
    if (old !== undefined && JSON.stringify(old) === JSON.stringify(next)) return;
    const panels = new Map(this.snapshot.panels).set(info.id, next);
    const stack =
      this.place(info.id, next) === "float" && !this.snapshot.stack.includes(info.id)
        ? [...this.snapshot.stack, info.id]
        : this.snapshot.stack;
    this.set({ panels, stack });
  }

  remove(id: string): void {
    this.closeWindow(id);
    if (!this.snapshot.panels.has(id)) return;
    const panels = new Map(this.snapshot.panels);
    panels.delete(id);
    this.set({ panels, stack: this.snapshot.stack.filter((s) => s !== id) });
  }

  private patchPanel(id: string, patch: Partial<PanelInfo>): void {
    const old = this.snapshot.panels.get(id);
    if (old === undefined) return;
    if (Object.entries(patch).every(([k, v]) => old[k as keyof PanelInfo] === v)) return;
    this.set({ panels: new Map(this.snapshot.panels).set(id, { ...old, ...patch }) });
  }

  setStatus(id: string, status: string): void {
    this.patchPanel(id, { status });
  }

  setCompact(id: string, compact: boolean): void {
    this.patchPanel(id, { compact });
  }

  private saved(id: string, info = this.snapshot.panels.get(id)): PanelLayout {
    return (
      this.snapshot.layout.panels[id] ?? {
        place: info?.defaultPlace ?? "dock",
        back: info?.defaultPlace ?? "dock",
        rect: null,
        win: null,
      }
    );
  }

  private save(id: string, patch: Partial<PanelLayout>): void {
    this.setLayout({
      panels: { ...this.snapshot.layout.panels, [id]: { ...this.saved(id), ...patch } },
    });
  }

  /**
   * Where the panel is now. A remembered own window that is not open (after a reload: a browser
   * opens windows only on a click) counts as the place it came from.
   */
  place(id: string, info?: PanelInfo): Place {
    const saved = this.saved(id, info);
    const place =
      saved.place !== "window" ? saved.place : this.windows.has(id) ? "window" : saved.back;
    return place === "float" && !this.snapshot.floating ? "dock" : place;
  }

  setFloating(floating: boolean): void {
    if (floating !== this.snapshot.floating) this.set({ floating });
  }

  /** The docked panel whose content the dock shows. */
  dockActive(): string | null {
    const docked = dockPanels(this.snapshot).filter((p) => this.place(p.id) === "dock");
    const active = docked.find((p) => p.id === this.snapshot.dockTab);
    return (active ?? docked[0])?.id ?? null;
  }

  rect(id: string, view: Size): Rect {
    const info = this.snapshot.panels.get(id);
    const saved = this.saved(id).rect;
    if (saved !== null) return saved;
    const n = Math.max(0, this.snapshot.stack.indexOf(id));
    return defaultRect(n, view, info?.defaultSize ?? DEFAULT_PANEL);
  }

  setRect(id: string, rect: Rect): void {
    this.save(id, { rect });
  }

  /** Bring to front: choose the docked tab, or move to the top of the floating panels. */
  raise(id: string): void {
    const { stack, dockTab } = this.snapshot;
    const place = this.place(id);
    if (place === "float" && stack.at(-1) !== id) {
      this.set({ stack: [...stack.filter((s) => s !== id), id] });
    } else if (place === "dock" && dockTab !== id) {
      this.set({ dockTab: id });
    }
  }

  /** Raise, and focus the panel's own window (only for a click on its tab). */
  reveal(id: string): void {
    this.raise(id);
    this.windows.get(id)?.win.focus();
  }

  move(id: string, place: Place): void {
    const info = this.snapshot.panels.get(id);
    if (info === undefined) return;
    const from = this.place(id);
    if (from === place) return;
    if (place === "window") {
      const size = this.saved(id).win ?? info.defaultSize;
      const opened = openPanelWindow(id, info.title, size, (win) => this.windowClosed(id, win));
      if (opened === null) {
        toasts.push({
          key: "popup-blocked",
          tone: "warn",
          title: "The browser blocked the new window",
          body: "Allow pop-ups for this site (the icon in the address bar), then try again.",
        });
        return;
      }
      this.windows.set(id, opened);
      for (const [listener, attached] of this.windowListeners) {
        attached.set(opened.win, listener(opened.win));
      }
      this.save(id, { place: "window", back: from === "float" ? "float" : "dock" });
      this.set({ stack: this.snapshot.stack.filter((s) => s !== id) });
      return;
    }
    this.closeWindow(id);
    this.save(id, { place });
    const rest = this.snapshot.stack.filter((s) => s !== id);
    this.set({
      stack: place === "float" ? [...rest, id] : rest,
      dockTab: place === "dock" ? id : this.snapshot.dockTab,
    });
  }

  // -- own windows -----------------------------------------------------------------------------

  panelWindow(id: string): PanelWindow | null {
    return this.windows.get(id) ?? null;
  }

  /** True while an own window is visible (keep polling although the main window is hidden). */
  hasVisibleWindow(): boolean {
    return [...this.windows.values()].some((w) => !w.win.closed && !w.win.document.hidden);
  }

  /** Run `attach` for the main window and every own window, now and later (shortcuts). */
  onEachWindow(attach: (win: Window) => () => void): () => void {
    const attached = new Map<Window, () => void>([[window, attach(window)]]);
    for (const { win } of this.windows.values()) attached.set(win, attach(win));
    this.windowListeners.set(attach, attached);
    return () => {
      for (const detach of attached.values()) detach();
      this.windowListeners.delete(attach);
    };
  }

  private closeWindow(id: string): void {
    const open = this.windows.get(id);
    if (open === undefined) return;
    this.windows.delete(id);
    this.forget(open.win);
    open.dispose();
  }

  private forget(win: Window): void {
    for (const attached of this.windowListeners.values()) {
      attached.get(win)?.();
      attached.delete(win);
    }
  }

  private windowClosed(id: string, size: Size): void {
    const open = this.windows.get(id);
    if (open === undefined) return;
    this.windows.delete(id);
    this.forget(open.win);
    const back = this.saved(id).back;
    this.save(id, { place: back, win: size });
    const rest = this.snapshot.stack.filter((s) => s !== id);
    this.set({
      stack: back === "float" ? [...rest, id] : rest,
      dockTab: back === "dock" ? id : this.snapshot.dockTab,
    });
  }

  /** The main window goes away: take the own windows along (the layout stays remembered). */
  closeAllWindows(): void {
    for (const id of [...this.windows.keys()]) this.closeWindow(id);
  }

  // -- dock, inspector, presets ------------------------------------------------------------------

  dockSlot(): HTMLElement | null {
    return this.slot;
  }

  setDockSlot = (el: HTMLElement | null): void => {
    if (this.slot === el) return;
    this.slot = el;
    this.set({});
  };

  setSizes(patch: Partial<Pick<Layout, "dockHeight" | "dockWidth" | "inspectorWidth">>): void {
    this.setLayout(patch);
  }

  /** A preset docks everything and takes its own proportions. */
  applyPreset(preset: Preset): void {
    for (const id of [...this.windows.keys()]) this.closeWindow(id);
    const panels = Object.fromEntries(
      Object.entries(this.snapshot.layout.panels).map(([id, p]) => [
        id,
        { ...p, place: "dock" as const, back: "dock" as const },
      ]),
    );
    // A panel that floats by default goes back into the dock as well.
    for (const id of this.snapshot.panels.keys()) {
      panels[id] ??= { place: "dock", back: "dock", rect: null, win: null };
    }
    this.setLayout({ preset, dockHeight: null, dockWidth: null, panels });
    this.set({ stack: [] });
  }

  /** Forget everything that was moved or resized. */
  reset(): void {
    for (const id of [...this.windows.keys()]) this.closeWindow(id);
    this.setLayout(DEFAULT_LAYOUT);
    this.set({
      stack: [...this.snapshot.panels.values()]
        .filter((p) => p.defaultPlace === "float")
        .map((p) => p.id),
    });
  }

  viewportChanged = (): void => {
    this.set({ viewport: this.snapshot.viewport + 1 });
  };
}

/** The panels with a tab in the decoder dock, in tab order. */
export function dockPanels(s: WorkspaceSnapshot): PanelInfo[] {
  return [...s.panels.values()]
    .filter((p) => p.home === "dock")
    .sort((a, b) => a.order - b.order || a.id.localeCompare(b.id));
}
