// Declares a panel of the workspace. The content is rendered into one element of its own that is
// moved between the dock, a floating frame and an own window, so it is never remounted by a move:
// its state, sockets and canvases survive.

import { useContext, useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { PanelContext, WorkspaceContext, useWorkspace } from "./context";
import { FloatFrame, TitleText } from "./FloatFrame";
import { DEFAULT_PANEL, type Size } from "./geometry";
import { HostDocumentContext } from "./hostDocument";
import { PanelControls } from "./PanelControls";
import type { PanelTab } from "./store";

export interface WorkspacePanelProps {
  /** Stable across reloads: the layout is remembered under it. */
  id: string;
  title: string;
  home?: "dock" | "screen";
  defaultPlace?: "dock" | "float";
  defaultSize?: Size;
  /** Position of the dock tab. */
  order?: number;
  tab?: PanelTab;
  narrowClass?: string;
  children: ReactNode;
}

export function WorkspacePanel({
  id,
  title,
  home = "dock",
  defaultPlace = "dock",
  defaultSize = DEFAULT_PANEL,
  order = 0,
  tab,
  narrowClass,
  children,
}: WorkspacePanelProps) {
  const store = useContext(WorkspaceContext);
  const [, snap] = useWorkspace();
  const [host] = useState(() => {
    const el = document.createElement("div");
    el.className = "flex min-h-0 flex-1 flex-col";
    el.setAttribute("data-panel-content", "");
    return el;
  });
  const [floatBody, setFloatBody] = useState<HTMLDivElement | null>(null);
  const [screenSlot, setScreenSlot] = useState<HTMLDivElement | null>(null);

  // After every render (cheap when nothing changed): the tab texts follow the decoder.
  useEffect(() => {
    store.declare({
      id,
      title,
      home,
      defaultPlace,
      defaultSize,
      order,
      tab: tab ?? { label: title },
      narrowClass,
    });
  });
  useEffect(() => () => store.remove(id), [store, id]);

  const info = snap.panels.get(id);
  const place = info === undefined ? defaultPlace : store.place(id, info);
  const own = place === "window" ? store.panelWindow(id) : null;
  const visible =
    info !== undefined && (place !== "dock" || home === "screen" || store.dockActive() === id);
  const target = !visible
    ? null
    : own !== null
      ? own.body
      : place === "float"
        ? floatBody
        : home === "screen"
          ? screenSlot
          : store.dockSlot();

  useLayoutEffect(() => {
    if (target === null) return;
    target.append(host);
    return () => host.remove();
  }, [host, target]);

  const handle = useMemo(() => ({ id, place }), [id, place]);
  if (info === undefined) return null;
  return (
    <PanelContext.Provider value={handle}>
      {home === "screen" && <div ref={setScreenSlot} className="contents" />}
      {visible &&
        createPortal(
          <HostDocumentContext.Provider value={own?.win.document ?? null}>
            {children}
          </HostDocumentContext.Provider>,
          host,
          id,
        )}
      {place === "float" &&
        createPortal(
          <FloatFrame info={info} z={snap.stack.indexOf(id)} bodyRef={setFloatBody} />,
          document.body,
        )}
      {own !== null &&
        createPortal(
          <HostDocumentContext.Provider value={own.win.document}>
            <header className="flex h-10 items-center gap-2 border-b border-border bg-surface-2 pr-1 pl-3">
              <TitleText info={info} />
              <PanelControls id={id} />
            </header>
          </HostDocumentContext.Provider>,
          own.header,
        )}
    </PanelContext.Provider>
  );
}
