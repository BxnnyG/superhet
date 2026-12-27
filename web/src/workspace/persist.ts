// The remembered layout: a versioned JSON document, read tolerantly (anything broken falls back to
// the default, field by field).
//
// It lives in localStorage, so it is per browser. To store it per user on the server later,
// implement `LayoutStorage` on top of a REST document (the string is opaque and small) and pass it
// to `new WorkspaceStore(storage)`; `load` is synchronous, so fetch the document before the app is
// shown (next to the session) and keep it in the adapter.

import { MIN_PANEL, type Rect } from "./geometry";

export const LAYOUT_STORAGE_KEY = "superhet.workspace.v1";
export const LAYOUT_VERSION = 1;

export const PRESETS = ["standard", "focus", "side"] as const;
export type Preset = (typeof PRESETS)[number];

export const PRESET_LABEL: Record<Preset, string> = {
  standard: "Standard",
  focus: "Decoder focus",
  side: "Side by side",
};

/** `dock` is a panel's home: the decoder dock, or the full screen for the ADS-B view. */
export type Place = "dock" | "float" | "window";

export interface PanelLayout {
  place: Place;
  /** Where the panel was before it got its own window. */
  back: "dock" | "float";
  rect: Rect | null;
  /** Last size of the panel's own window. */
  win: { w: number; h: number } | null;
}

export interface Layout {
  preset: Preset;
  /** Dock height (bottom) and width (side by side) in px; null = the preset's share. */
  dockHeight: number | null;
  dockWidth: number | null;
  /** Inspector column width in px; null = 24rem. */
  inspectorWidth: number | null;
  panels: Readonly<Record<string, PanelLayout>>;
}

export const DEFAULT_LAYOUT: Layout = {
  preset: "standard",
  dockHeight: null,
  dockWidth: null,
  inspectorWidth: null,
  panels: {},
};

export interface LayoutStorage {
  load: () => string | null;
  save: (value: string) => void;
}

export const localLayoutStorage: LayoutStorage = {
  load: () => {
    try {
      return window.localStorage.getItem(LAYOUT_STORAGE_KEY);
    } catch {
      return null;
    }
  },
  save: (value) => {
    try {
      window.localStorage.setItem(LAYOUT_STORAGE_KEY, value);
    } catch {
      // Not persisted; the layout still applies for this session.
    }
  },
};

const isRec = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);
const num = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const px = (v: unknown): number | null => (num(v) && v > 0 && v < 20_000 ? Math.round(v) : null);

function parseRect(v: unknown): Rect | null {
  if (!isRec(v) || !num(v.x) || !num(v.y) || !num(v.w) || !num(v.h)) return null;
  return { x: v.x, y: v.y, w: Math.max(v.w, MIN_PANEL.w), h: Math.max(v.h, MIN_PANEL.h) };
}

function parsePanel(v: unknown): PanelLayout | null {
  if (!isRec(v)) return null;
  const place = v.place;
  if (place !== "dock" && place !== "float" && place !== "window") return null;
  const win = isRec(v.win) ? v.win : {};
  const w = px(win.w);
  const h = px(win.h);
  return {
    place,
    back: v.back === "float" ? "float" : "dock",
    rect: parseRect(v.rect),
    win: w !== null && h !== null ? { w, h } : null,
  };
}

export function parseLayout(raw: string | null): Layout {
  if (raw === null) return DEFAULT_LAYOUT;
  let doc: unknown;
  try {
    doc = JSON.parse(raw);
  } catch {
    return DEFAULT_LAYOUT;
  }
  if (!isRec(doc) || doc.version !== LAYOUT_VERSION) return DEFAULT_LAYOUT;
  const panels: Record<string, PanelLayout> = {};
  if (isRec(doc.panels)) {
    for (const [id, value] of Object.entries(doc.panels)) {
      const panel = parsePanel(value);
      if (panel !== null) panels[id] = panel;
    }
  }
  return {
    preset: PRESETS.find((p) => p === doc.preset) ?? "standard",
    dockHeight: px(doc.dockHeight),
    dockWidth: px(doc.dockWidth),
    inspectorWidth: px(doc.inspectorWidth),
    panels,
  };
}

export function serializeLayout(layout: Layout): string {
  return JSON.stringify({ version: LAYOUT_VERSION, ...layout });
}
