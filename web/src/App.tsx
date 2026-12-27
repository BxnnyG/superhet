import { useCallback, useState, useSyncExternalStore } from "react";
import { AdsbView } from "./adsb/AdsbView";
import { BookmarkEditorHost } from "./bookmarks/BookmarkEditor";
import { PaletteHost } from "./palette/PaletteHost";
import { EDIT_FREQUENCY_EVENT, emitAppEvent } from "./shell/appEvents";
import { DigitalDock } from "./digital/DigitalDock";
import { Inspector } from "./shell/Inspector";
import { useInspector } from "./shell/inspector";
import { MobileTabBar } from "./shell/MobileTabBar";
import { ShortcutsDialog } from "./shell/ShortcutsDialog";
import { StatusBar } from "./shell/StatusBar";
import { TopBar } from "./shell/TopBar";
import { TuningStrip } from "./shell/TuningStrip";
import { usePermissions } from "./auth/context";
import { useReceiver } from "./shell/useReceiver";
import { useShortcuts, type ShortcutContext } from "./shell/useShortcuts";
import { saveAllReplays } from "./recordings/saveAll";
import { VfoTabs } from "./shell/VfoTabs";
import { ChunkBoundary } from "./stale/ChunkBoundary";
import { SpectrumView } from "./spectrum/SpectrumView";
import { useTheme } from "./ui/theme";
import { SHELL_QUERY, useMediaQuery } from "./shell/useMediaQuery";
import { Toaster, cn } from "./ui";
import { WorkspacePanel, workspace } from "./workspace";

const ADSB_SIZE = { w: 1100, h: 660 };

interface Props {
  device?: string;
}

/**
 * Fixed shell, the page never scrolls: top bar, the tuning strip, the VFO tab row, the spectrum
 * with the waterfall filling what is left, the inspector on the right and the status bar. Only the
 * inspector tab bodies scroll.
 */
export function App({ device = "dev0" }: Props) {
  const r = useReceiver(device);
  const [theme, setTheme] = useTheme();
  const inspector = useInspector();
  // A selector: moving or resizing panels must not re-render the whole app.
  const preset = useSyncExternalStore(
    workspace.subscribe,
    () => workspace.getSnapshot().layout.preset,
  );
  const wide = useMediaQuery(SHELL_QUERY);
  const sideBySide = wide && preset === "side";
  const perms = usePermissions();
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const openPalette = useCallback(() => setPaletteOpen(true), []);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const togglePalette = useCallback(() => setPaletteOpen((o) => !o), []);

  const adsbOpen = useSyncExternalStore(r.adsb.subscribe, r.adsb.getSnapshot).viewOpen;
  const panelsShown =
    useSyncExternalStore(r.panels.subscribe, r.panels.getSnapshot).panels.length > 0;

  const shortcutCtx: ShortcutContext = {
    vfoCtl: r.vfoCtl,
    audio: r.audio,
    autoSquelch: r.autoSquelch,
    step: r.step,
    zoom: (factor) => r.viewActions.current.zoom(factor),
    resetZoom: () => r.viewActions.current.reset(),
    createVfoAt: r.createVfoAt,
    centerHz: r.tuningSnap.display?.centerHz ?? null,
    startBookmark: r.startBookmark,
    saveReplayAll:
      perms.isOperator && !perms.deviceReadOnly ? () => void saveAllReplays(device) : undefined,
    openHelp: openShortcuts,
    toggleInspector: inspector.toggle,
    focusFrequency: () => emitAppEvent(EDIT_FREQUENCY_EVENT),
    openPalette,
    togglePalette,
    stepChannels: r.stepChannels,
    scan: perms.canTune
      ? {
          toggle: () => r.scan.toggle(),
          togglePause: () => r.scan.togglePause(),
          skipNow: () => r.scan.skipNow(),
          lockoutHeld: () => r.scan.lockoutHeld(),
          showTab: () => inspector.show("scanner"),
        }
      : undefined,
  };
  useShortcuts(shortcutCtx);

  return (
    <div className="flex h-full flex-col overflow-hidden bg-surface-0 text-fg">
      <TopBar
        r={r}
        theme={theme}
        onTheme={setTheme}
        onShortcuts={openShortcuts}
        onPalette={openPalette}
        inspector={inspector}
      />
      {r.errors.length > 0 && (
        <div
          role="alert"
          className="shrink-0 border-b border-border bg-danger-soft px-4 py-1.5 text-xs text-danger"
        >
          {r.errors.join(" · ")}
        </div>
      )}
      <TuningStrip r={r} />
      <div className="flex min-h-0 flex-1">
        <main className="flex min-h-0 min-w-0 flex-1 flex-col">
          <h1 className="sr-only">Superhet spectrum and waterfall</h1>
          <VfoTabs r={r} />
          {/* Spectrum and the decoder dock: stacked, or side by side (layout preset). */}
          <div className={cn("flex min-h-0 flex-1", sideBySide ? "flex-row" : "flex-col")}>
            <div className="min-h-0 min-w-0 flex-1 p-3">
              <div className="size-full overflow-hidden rounded-xl border border-border-strong">
                <SpectrumView
                  device={device}
                  controller={r.levelController}
                  tuning={r.spectrumTuning}
                  vfoCtl={r.vfoCtl}
                  step={r.step}
                  createVfoAt={r.createVfoAt}
                  overlaySettings={r.overlay}
                  bookmarks={r.bookmarks}
                  channels={r.channels}
                  onAnnotationTune={(t, newVfo) => (newVfo ? r.tuneNew(t) : r.tuneTo(t))}
                  metrics={r.metrics}
                  registerView={r.registerView}
                  onStatus={r.setStatus}
                  onInfo={r.setInfo}
                  onError={r.setSpectrumError}
                />
              </div>
            </div>
            <ChunkBoundary>
              <DigitalDock
                plugins={r.plugins}
                device={r.device}
                vfos={r.vfoSnap.vfos}
                selectedId={r.selected?.id ?? null}
                adsb={r.adsb}
                tune={{ device: r.tuningSnap.state, onTune: (freqHz) => r.tuneTo({ freqHz }) }}
              />
            </ChunkBoundary>
          </div>
        </main>
        <Inspector r={r} inspector={inspector} />
      </div>
      <StatusBar audio={r.audio} metrics={r.metrics} />
      {/* Last in the column: on phones the tab bar is the bottom edge, above the home indicator. */}
      <MobileTabBar inspector={inspector} hasPanels={panelsShown} />
      {adsbOpen && (
        <WorkspacePanel
          id="adsb"
          title="ADS-B aircraft"
          home="screen"
          defaultSize={ADSB_SIZE}
          tab={{ label: "ADS-B" }}
        >
          <ChunkBoundary>
            <AdsbView r={r} />
          </ChunkBoundary>
        </WorkspacePanel>
      )}
      <BookmarkEditorHost store={r.bookmarks} />
      {paletteOpen && (
        <PaletteHost r={r} inspector={inspector} shortcutCtx={shortcutCtx} onClose={closePalette} />
      )}
      {shortcutsOpen && <ShortcutsDialog onClose={() => setShortcutsOpen(false)} />}
      <Toaster />
    </div>
  );
}
