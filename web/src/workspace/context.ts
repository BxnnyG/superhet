// The store the components use, and what a panel's content can learn about its surroundings.

import { createContext, useContext, useEffect, useSyncExternalStore } from "react";
import { SHELL_QUERY } from "../shell/useMediaQuery";
import type { Place } from "./persist";
import { WorkspaceStore, type WorkspaceSnapshot } from "./store";

export const workspace = new WorkspaceStore();

if (typeof window !== "undefined") {
  window.addEventListener("pagehide", () => workspace.closeAllWindows());
  window.addEventListener("resize", workspace.viewportChanged);
  const wide = window.matchMedia?.(SHELL_QUERY);
  if (wide !== undefined) {
    workspace.setFloating(wide.matches);
    wide.addEventListener("change", (e) => workspace.setFloating(e.matches));
  }
}

export const WorkspaceContext = createContext<WorkspaceStore>(workspace);

export function useWorkspace(): [WorkspaceStore, WorkspaceSnapshot] {
  const store = useContext(WorkspaceContext);
  return [store, useSyncExternalStore(store.subscribe, store.getSnapshot)];
}

export interface PanelHandle {
  id: string;
  /** Effective place; `dock` is the panel's home. */
  place: Place;
}

export const PanelContext = createContext<PanelHandle | null>(null);

/** Inside a panel: where it is; null outside of one. */
export function usePanel(): PanelHandle | null {
  return useContext(PanelContext);
}

/** Show `status` in the panel's title bar while mounted. */
export function usePanelStatus(status: string): void {
  const store = useContext(WorkspaceContext);
  const id = useContext(PanelContext)?.id;
  useEffect(() => {
    if (id !== undefined) store.setStatus(id, status);
  }, [store, id, status]);
}

/** Tell the dock that the content is collapsed to its header. */
export function usePanelCompact(compact: boolean): void {
  const store = useContext(WorkspaceContext);
  const id = useContext(PanelContext)?.id;
  useEffect(() => {
    if (id !== undefined) store.setCompact(id, compact);
  }, [store, id, compact]);
}
