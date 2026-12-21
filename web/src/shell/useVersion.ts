import { useEffect, useState } from "react";
import { createUpdatesApi } from "../admin/updatesApi";

// The version the server reports, and (for admins) whether the update check found a newer one.
// Both are asked once and remembered for a while; a failure is silent, the menus just show less.

const TTL_MS = 10 * 60_000;

interface Memo<T> {
  at: number;
  value: Promise<T>;
}

let versionMemo: Memo<string | null> | null = null;
let availableMemo: Memo<string | null> | null = null;

function fresh<T>(memo: Memo<T> | null): Promise<T> | null {
  return memo !== null && Date.now() - memo.at < TTL_MS ? memo.value : null;
}

const listeners = new Set<(latest: string | null) => void>();

/** The About and updates page learned something newer than the cache: tell every menu. */
export function publishAvailableUpdate(latest: string | null) {
  availableMemo = { at: Date.now(), value: Promise.resolve(latest) };
  listeners.forEach((l) => l(latest));
}

/** Forget what was learned (after an update, in tests). */
export function resetVersionCache() {
  versionMemo = null;
  availableMemo = null;
}

/** The server's version, or null while unknown. */
export function useServerVersion(): string | null {
  const [version, setVersion] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    const pending = fresh(versionMemo) ?? createUpdatesApi().publicVersion();
    versionMemo = { at: Date.now(), value: pending };
    pending.then(
      (v) => {
        if (alive) setVersion(v);
      },
      () => undefined,
    );
    return () => {
      alive = false;
    };
  }, []);
  return version;
}

/** The newer release the update check found (admins only), or null. */
export function useAvailableUpdate(enabled: boolean): string | null {
  const [latest, setLatest] = useState<string | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    const pending =
      fresh(availableMemo) ??
      createUpdatesApi()
        .get()
        .then((info) => (info.updateAvailable ? info.latest : null))
        .catch(() => null);
    availableMemo = { at: Date.now(), value: pending };
    pending.then((v) => {
      if (alive) setLatest(v);
    });
    listeners.add(setLatest);
    return () => {
      alive = false;
      listeners.delete(setLatest);
    };
  }, [enabled]);
  return latest;
}
