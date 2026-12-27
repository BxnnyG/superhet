// The window buttons of a panel: float, own window, back, and a menu with the keyboard way to
// move and resize. Hidden below 900 px, where everything stays a tab or a sheet.

import { SHELL_QUERY, useMediaQuery } from "../shell/useMediaQuery";
import { IconButton, PlainButton } from "../ui";
import { Popover } from "../ui/Popover";
import { useContext } from "react";
import { WorkspaceContext, usePanel } from "./context";
import { DockIcon, FloatIcon, MoreIcon, WindowIcon } from "./icons";
import { PRESETS, PRESET_LABEL } from "./persist";

export type KeyMode = "move" | "resize";

const ITEM =
  "focus-ring block w-full rounded-md px-2 py-1.5 text-left text-sm text-fg hover:bg-surface-2";

export function LayoutItems({ close }: { close: () => void }) {
  const store = useContext(WorkspaceContext);
  return (
    <>
      {PRESETS.map((p) => (
        <PlainButton
          key={p}
          className={ITEM}
          aria-pressed={store.getSnapshot().layout.preset === p}
          onClick={() => {
            store.applyPreset(p);
            close();
          }}
        >
          Layout: {PRESET_LABEL[p]}
        </PlainButton>
      ))}
      <PlainButton
        className={ITEM}
        onClick={() => {
          store.reset();
          close();
        }}
      >
        Reset layout
      </PlainButton>
    </>
  );
}

/** `id` for the dock's strip; inside a panel it is taken from the context. */
export function PanelControls({
  id,
  onKeyMode,
}: {
  id?: string;
  onKeyMode?: (mode: KeyMode) => void;
}) {
  const store = useContext(WorkspaceContext);
  const panel = usePanel();
  const wide = useMediaQuery(SHELL_QUERY);
  const target = id ?? panel?.id;
  if (!wide || target === undefined) return null;
  const place = store.place(target);
  const title = store.getSnapshot().panels.get(target)?.title ?? "panel";
  return (
    <span className="flex shrink-0 items-center gap-0.5">
      {place !== "dock" && (
        <IconButton label={`Dock ${title}`} size="sm" onClick={() => store.move(target, "dock")}>
          <DockIcon />
        </IconButton>
      )}
      {place !== "float" && (
        <IconButton label={`Float ${title}`} size="sm" onClick={() => store.move(target, "float")}>
          <FloatIcon />
        </IconButton>
      )}
      {place !== "window" && (
        <IconButton
          label={`Open ${title} in its own window`}
          size="sm"
          tooltipAlign="end"
          onClick={() => store.move(target, "window")}
        >
          <WindowIcon />
        </IconButton>
      )}
      <Popover
        label={`${title} window menu`}
        panelClassName="w-56 p-1"
        trigger={({ props }) => (
          <IconButton label="Window menu" size="sm" tooltipAlign="end" {...props}>
            <MoreIcon />
          </IconButton>
        )}
      >
        {(close) => (
          <>
            {onKeyMode !== undefined && (
              <>
                <PlainButton
                  className={ITEM}
                  onClick={() => {
                    close();
                    onKeyMode("move");
                  }}
                >
                  Move with arrow keys
                </PlainButton>
                <PlainButton
                  className={ITEM}
                  onClick={() => {
                    close();
                    onKeyMode("resize");
                  }}
                >
                  Resize with arrow keys
                </PlainButton>
                <hr className="my-1 border-border" />
              </>
            )}
            <LayoutItems close={close} />
          </>
        )}
      </Popover>
    </span>
  );
}
