import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toasts } from "../ui";
import { parseLayout } from "./persist";
import { WorkspaceStore, type PanelInfo } from "./store";

function memory() {
  let value: string | null = null;
  return { load: () => value, save: (v: string) => void (value = v) };
}

const info = (id: string, order = 0): Omit<PanelInfo, "status" | "compact"> => ({
  id,
  title: id,
  home: "dock",
  defaultPlace: "dock",
  defaultSize: { w: 600, h: 400 },
  order,
  tab: { label: id },
});

/** A stand-in for `window.open`: enough of a window for popup.ts. */
function fakeWindow() {
  const doc = document.implementation.createHTMLDocument();
  const events = new EventTarget();
  const win = {
    document: doc,
    closed: false,
    innerWidth: 700,
    innerHeight: 500,
    focus: vi.fn(),
    close: vi.fn(() => void (win.closed = true)),
    addEventListener: events.addEventListener.bind(events),
    removeEventListener: events.removeEventListener.bind(events),
  };
  return win;
}

let popup: ReturnType<typeof fakeWindow> | null;

beforeEach(() => {
  popup = fakeWindow();
  vi.spyOn(window, "open").mockImplementation(() => popup as unknown as Window);
  vi.useFakeTimers();
  toasts.clear();
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function setup(storage = memory()) {
  const store = new WorkspaceStore(storage);
  store.declare(info("a", 1));
  store.declare(info("b", 2));
  return { store, storage };
}

describe("places of a panel", () => {
  it("floats, comes to front and docks again, remembering size and position", () => {
    const { store, storage } = setup();
    expect(store.dockActive()).toBe("a");
    store.move("a", "float");
    store.move("b", "float");
    expect(store.getSnapshot().stack).toEqual(["a", "b"]);
    expect(store.dockActive()).toBeNull();
    store.raise("a");
    expect(store.getSnapshot().stack).toEqual(["b", "a"]);
    store.setRect("a", { x: 10, y: 20, w: 600, h: 400 });
    store.move("a", "dock");
    expect(store.dockActive()).toBe("a");
    expect(parseLayout(storage.load()).panels.a).toMatchObject({
      place: "dock",
      rect: { x: 10, y: 20, w: 600, h: 400 },
    });
  });

  it("keeps the docked tab when a floated panel is chosen", () => {
    const { store } = setup();
    store.raise("b");
    store.move("a", "float");
    store.raise("a");
    expect(store.dockActive()).toBe("b");
  });

  it("docks floating panels on narrow screens without forgetting them", () => {
    const { store } = setup();
    store.move("a", "float");
    store.setFloating(false);
    expect(store.place("a")).toBe("dock");
    store.setFloating(true);
    expect(store.place("a")).toBe("float");
  });

  it("opens an own window and returns to the last place when the user closes it", () => {
    const { store, storage } = setup();
    store.move("a", "float");
    store.move("a", "window");
    expect(store.place("a")).toBe("window");
    expect(store.getSnapshot().stack).toEqual([]);
    vi.advanceTimersByTime(500);
    popup!.closed = true;
    vi.advanceTimersByTime(1000);
    expect(store.place("a")).toBe("float");
    expect(parseLayout(storage.load()).panels.a?.win).toEqual({ w: 700, h: 500 });
  });

  it("closes the windows with the main window and after a reload shows the last place", () => {
    const { store, storage } = setup();
    store.move("a", "window");
    // What a reload reads: the window was never closed by the user.
    const reloaded = new WorkspaceStore(memory());
    expect(reloaded.place("a")).toBe("dock");
    store.closeAllWindows();
    expect(popup!.close).toHaveBeenCalled();
    expect(setup(storage).store.place("a")).toBe("dock");
  });

  it("attaches per-window listeners to every window and detaches them", () => {
    const { store } = setup();
    const detach = vi.fn();
    const attach = vi.fn(() => detach);
    const off = store.onEachWindow(attach);
    store.move("a", "window");
    expect(attach).toHaveBeenCalledTimes(2);
    store.move("a", "dock");
    expect(detach).toHaveBeenCalledTimes(1);
    off();
    expect(detach).toHaveBeenCalledTimes(2);
  });

  it("explains a blocked pop-up and leaves the panel where it is", () => {
    const { store } = setup();
    popup = null;
    store.move("a", "window");
    expect(store.place("a")).toBe("dock");
    expect(toasts.getSnapshot()[0]?.title).toMatch(/blocked/);
  });

  it("applies presets (everything docks) and resets", () => {
    const { store } = setup();
    store.setSizes({ dockHeight: 500, inspectorWidth: 500 });
    store.move("a", "window");
    store.applyPreset("side");
    expect(popup!.close).toHaveBeenCalled();
    expect(store.place("a")).toBe("dock");
    expect(store.getSnapshot().layout).toMatchObject({ preset: "side", dockHeight: null });
    expect(store.getSnapshot().layout.inspectorWidth).toBe(500);
    store.reset();
    expect(store.getSnapshot().layout).toMatchObject({
      preset: "standard",
      inspectorWidth: null,
      panels: {},
    });
  });

  it("closes the window of a panel that goes away", () => {
    const { store } = setup();
    store.move("a", "window");
    store.remove("a");
    expect(popup!.close).toHaveBeenCalled();
  });
});
