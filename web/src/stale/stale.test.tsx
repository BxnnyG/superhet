import { act, render, screen, fireEvent } from "@testing-library/react";
import { lazy, Suspense } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SERVER_CONNECTED_EVENT, emitAppEvent } from "../shell/appEvents";
import { ChunkBoundary } from "./ChunkBoundary";
import { isGone } from "./chunkError";
import { StaleStore, staleStore } from "./store";
import { UpdateNotice } from "./UpdateNotice";
import { startStaleWatch } from "./watch";

afterEach(() => {
  staleStore.reset();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const flush = () => act(() => new Promise<void>((r) => setTimeout(r, 0)));

describe("version check", () => {
  it("shows a notice after a reconnect finds another version, and never reloads itself", async () => {
    const store = new StaleStore("1.0.0");
    const reload = vi.fn();
    let server = "1.0.0+abc";
    render(<UpdateNotice store={store} reload={reload} />);
    const stop = startStaleWatch(store, () => Promise.resolve(server));
    await flush();
    expect(screen.queryByTestId("update-notice")).toBeNull();

    server = "1.1.0";
    act(() => emitAppEvent(SERVER_CONNECTED_EVENT));
    await flush();
    expect(screen.getByRole("status").textContent).toContain("1.1.0");
    expect(reload).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect(reload).toHaveBeenCalledOnce();

    // Dismissed stays dismissed for this version, a further update asks again.
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    act(() => emitAppEvent(SERVER_CONNECTED_EVENT));
    await flush();
    expect(screen.queryByTestId("update-notice")).toBeNull();
    server = "1.2.0";
    act(() => emitAppEvent(SERVER_CONNECTED_EVENT));
    await flush();
    expect(screen.getByRole("status").textContent).toContain("1.2.0");
    stop();
  });

  it("without a version of its own compares with the first answer", () => {
    const store = new StaleStore("");
    expect(store.serverVersion("0.1.0+dev")).toBe(false);
    expect(store.serverVersion("0.2.0")).toBe(true);
    expect(store.getSnapshot()).toEqual({ reason: "version", version: "0.2.0" });
  });

  it("an unreachable server changes nothing", async () => {
    const store = new StaleStore("1.0.0");
    const stop = startStaleWatch(store, () => Promise.resolve(null));
    await flush();
    expect(store.getSnapshot()).toBeNull();
    stop();
  });
});

describe("missing chunk", () => {
  it("is contained, keeps the rest of the app and raises the notice", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const Gone = lazy(() =>
      Promise.reject(new TypeError("Failed to fetch dynamically imported module: /assets/x.js")),
    );
    render(
      <>
        <p>still playing</p>
        <ChunkBoundary>
          <Suspense fallback={null}>
            <Gone />
          </Suspense>
        </ChunkBoundary>
        <UpdateNotice />
      </>,
    );
    expect(await screen.findByText(/This part of Superhet could not be loaded/)).toBeTruthy();
    expect(screen.getByText("still playing")).toBeTruthy();
    expect(screen.getByTestId("update-notice")).toBeTruthy();
  });

  it("reported by Vite raises the notice", () => {
    const store = new StaleStore("1.0.0");
    const stop = startStaleWatch(store, () => Promise.resolve(null));
    window.dispatchEvent(new Event("vite:preloadError"));
    expect(store.getSnapshot()?.reason).toBe("chunk");
    stop();
  });

  it("is told apart from other fetch failures by the 404", async () => {
    vi.stubGlobal("fetch", () => Promise.resolve(new Response(null, { status: 404 })));
    expect(await isGone("/assets/worklet.js")).toBe(true);
    vi.stubGlobal("fetch", () => Promise.reject(new TypeError("offline")));
    expect(await isGone("/assets/worklet.js")).toBe(false);
  });
});
