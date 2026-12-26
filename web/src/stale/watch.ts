// When to look: once at start, whenever an event socket (re)connects (the server restarts for an
// update, so its sockets reconnect) and when a hidden tab comes back. No timer of its own.

import { createUpdatesApi } from "../admin/updatesApi";
import { SERVER_CONNECTED_EVENT } from "../shell/appEvents";
import { resetVersionCache } from "../shell/useVersion";
import { staleStore, type StaleStore } from "./store";

/** A tab switched back and forth does not ask more often than this. */
const VISIBLE_GAP_MS = 60_000;

export function startStaleWatch(
  store: StaleStore = staleStore,
  fetchVersion: () => Promise<string | null> = () => createUpdatesApi().publicVersion(),
): () => void {
  let pending = false;
  let last = 0;
  const check = () => {
    if (pending) return;
    pending = true;
    last = Date.now();
    void fetchVersion()
      .then((version) => {
        // The menus remember the version for a while; make them ask again.
        if (version !== null && store.serverVersion(version)) resetVersionCache();
      })
      .catch(() => undefined)
      .finally(() => {
        pending = false;
      });
  };
  const visible = () => {
    if (document.visibilityState === "visible" && Date.now() - last >= VISIBLE_GAP_MS) check();
  };
  // Vite reports a dynamic import whose file (or stylesheet) could not be loaded.
  const chunk = () => store.chunkMissing();
  window.addEventListener(SERVER_CONNECTED_EVENT, check);
  window.addEventListener("vite:preloadError", chunk);
  document.addEventListener("visibilitychange", visible);
  check();
  return () => {
    window.removeEventListener(SERVER_CONNECTED_EVENT, check);
    window.removeEventListener("vite:preloadError", chunk);
    document.removeEventListener("visibilitychange", visible);
  };
}
