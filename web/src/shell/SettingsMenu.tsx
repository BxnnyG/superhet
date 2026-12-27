import { useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { WorkspaceContext } from "../workspace/context";
import { PRESETS } from "../workspace/persist";
import { SHELL_QUERY, useMediaQuery } from "./useMediaQuery";
import { Button, Field, IconButton, Kbd, SegmentedControl, SettingsIcon, cn } from "../ui";
import { PHONE_SHEET } from "../ui/Popover";
import { type ThemePreference } from "../ui/theme";
import { OPEN_SETTINGS_EVENT, useAppEvent } from "./appEvents";
import { AccountDialogs, AccountSection, type AccountDialogKind } from "./AccountSection";
import { getMwRaster, setMwRaster, subscribeMwRaster } from "../vfo/mwRaster";
import { getWheelMode, setWheelMode, subscribeWheelMode } from "../spectrum/wheelMode";

interface Props {
  theme: ThemePreference;
  onTheme: (theme: ThemePreference) => void;
  /** Open the keyboard shortcuts dialog. */
  onShortcuts: () => void;
}

const PRESET_SHORT = { standard: "Standard", focus: "Focus", side: "Side" } as const;

/** Settings popover (theme for now); the slot for future preferences. */
export function SettingsMenu({ theme, onTheme, onShortcuts }: Props) {
  const workspace = useContext(WorkspaceContext);
  const preset = useSyncExternalStore(
    workspace.subscribe,
    () => workspace.getSnapshot().layout.preset,
  );
  const wide = useMediaQuery(SHELL_QUERY);
  const wheel = useSyncExternalStore(subscribeWheelMode, getWheelMode);
  const mwRaster = useSyncExternalStore(subscribeMwRaster, getMwRaster);
  const [open, setOpen] = useState(false);
  const [accountDialog, setAccountDialog] = useState<AccountDialogKind | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  useAppEvent(OPEN_SETTINGS_EVENT, () => setOpen(true));

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onDown = (e: PointerEvent) => {
      if (rootRef.current && e.target instanceof Node && !rootRef.current.contains(e.target)) {
        setOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onDown);
    };
  }, [open]);

  return (
    <div ref={rootRef} className="relative">
      <IconButton
        label="Settings"
        className="max-phone:size-11"
        tooltipAlign="end"
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => setOpen((o) => !o)}
      >
        <SettingsIcon />
      </IconButton>
      {open && (
        <div
          role="dialog"
          aria-label="Settings"
          className={cn(
            "absolute top-full right-0 z-50 mt-2 flex w-64 flex-col gap-3 rounded-lg border border-border bg-surface-1 p-3 shadow-pop",
            PHONE_SHEET,
          )}
        >
          <Field label="Theme">
            <SegmentedControl
              aria-label="Theme"
              value={theme}
              onChange={onTheme}
              className="w-full"
              options={[
                { value: "system", label: "System" },
                { value: "light", label: "Light" },
                { value: "dark", label: "Dark" },
              ]}
            />
          </Field>
          <Field label="Mouse wheel">
            <SegmentedControl
              aria-label="Mouse wheel"
              value={wheel}
              onChange={setWheelMode}
              className="w-full"
              options={[
                { value: "zoom", label: "Zoom" },
                { value: "tune", label: "Tune" },
              ]}
            />
          </Field>
          <p className="text-xs text-fg-subtle">
            Zoom: the wheel zooms everywhere, Shift+wheel over the active passband changes its
            bandwidth, Shift or Alt+wheel elsewhere tunes the active VFO. Tune: the wheel tunes the
            active VFO; Ctrl+wheel zooms. Saved in this browser.
          </p>
          <Field label="Medium wave raster">
            <SegmentedControl
              aria-label="Medium wave raster"
              value={String(mwRaster)}
              onChange={(v) => setMwRaster(v === "10000" ? 10_000 : 9_000)}
              className="w-full"
              options={[
                { value: "9000", label: "9 kHz" },
                { value: "10000", label: "10 kHz" },
              ]}
            />
          </Field>
          <p className="text-xs text-fg-subtle">
            Tuning step on medium wave: 9 kHz (Europe, Africa, Asia) or 10 kHz (the Americas). Saved
            in this browser.
          </p>
          {wide && (
            <Field label="Layout">
              <SegmentedControl
                aria-label="Layout"
                value={preset}
                onChange={(p) => workspace.applyPreset(p)}
                className="w-full"
                options={PRESETS.map((p) => ({ value: p, label: PRESET_SHORT[p] }))}
              />
              <Button variant="secondary" size="sm" onClick={() => workspace.reset()}>
                Reset layout
              </Button>
            </Field>
          )}
          <Button
            variant="ghost"
            className="justify-between"
            onClick={() => {
              setOpen(false);
              onShortcuts();
            }}
          >
            Keyboard shortcuts
            <Kbd>?</Kbd>
          </Button>
          <AccountSection onClose={() => setOpen(false)} onDialog={setAccountDialog} />
        </div>
      )}
      <AccountDialogs kind={accountDialog} onClose={() => setAccountDialog(null)} />
    </div>
  );
}
