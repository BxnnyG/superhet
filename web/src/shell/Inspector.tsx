import { useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { AudioControls } from "../audio/AudioControls";
import { usePermissions } from "../auth/context";
import { BandPlanPanel } from "../bandplan/BandPlanPanel";
import { BookmarksPanel } from "../bookmarks/BookmarksPanel";
import { ChannelsPanel } from "../channels/ChannelsPanel";
import { AdsbPanel } from "../adsb/AdsbPanel";
import { DabPanel } from "../dab/DabPanel";
import { WeatherPanel } from "../weather/WeatherPanel";
import { RecordingsPanel } from "../recordings/RecordingsPanel";
import { ScannerPanel } from "../scanner/ScannerPanel";
import { DecodersTab } from "../decoders/DecodersTab";
import { PanelsTab } from "../panels/PanelsTab";
import { ProfilesPanel } from "../profiles/ProfilesPanel";
import { DisplayControls } from "../spectrum/DisplayControls";
import { ChevronDownIcon, CloseIcon, IconButton, Section, cn } from "../ui";
import { ReceiverPanel } from "../vfo/ReceiverPanel";
import { INSPECTOR_LABEL, visibleTabs, type InspectorState, type InspectorTab } from "./inspector";
import { SourceSettings } from "./SourceSettings";
import { tabIcon } from "./tabIcons";
import { TabStrip } from "./TabStrip";
import { PHONE_QUERY, useMediaQuery } from "./useMediaQuery";
import type { Receiver } from "./useReceiver";
import { WorkspaceContext } from "../workspace/context";
import { ResizeHandle } from "../workspace/ResizeHandle";

const tabId = (tab: InspectorTab) => `inspector-tab-${tab}`;
const PANEL_ID = "inspector-panel";

interface Props {
  r: Receiver;
  inspector: InspectorState;
}

/**
 * Right-hand inspector with the tabs Receiver | Bookmarks | Decoders | Display | Source. Docked as
 * a 352 px column on wide screens (collapsible, `]`), a right sheet from 600 to 900 px and a
 * bottom sheet below 600 px, where the tab bar at the bottom picks the tab. Each tab body scrolls
 * on its own; the page never does.
 */
export function Inspector({ r, inspector }: Props) {
  const { open, docked, setTab, close } = inspector;
  const workspace = useContext(WorkspaceContext);
  const width = useSyncExternalStore(
    workspace.subscribe,
    () => workspace.getSnapshot().layout.inspectorWidth,
  );
  const asideRef = useRef<HTMLElement>(null);
  const perms = usePermissions();
  const hasPanels =
    useSyncExternalStore(r.panels.subscribe, r.panels.getSnapshot).panels.length > 0;
  const tabs = visibleTabs(perms, hasPanels);
  // A tab the role cannot see (guests: bookmarks) falls back to the receiver.
  const tab: InspectorTab = tabs.includes(inspector.tab) ? inspector.tab : "receiver";
  const phoneUp = useMediaQuery(PHONE_QUERY);
  // Phone sheet: about two thirds of the screen (the spectrum stays visible above it), or all of
  // it below the top bar for panels with charts and long lists.
  const [tall, setTall] = useState(false);

  // A DAB block picked in the channel plan opens the DAB tab, which asks for the takeover.
  const pendingDab = useSyncExternalStore(r.dab.subscribe, r.dab.getSnapshot).pending;
  const { show } = inspector;
  useEffect(() => {
    if (pendingDab !== null) show("dab");
  }, [pendingDab, show]);

  // Docked and hidden: nothing is mounted, the spectrum takes the width.
  if (docked && !open) return null;
  return (
    <>
      {open && !docked && (
        <div
          aria-hidden="true"
          onClick={close}
          className="fixed inset-0 z-30 bg-overlay shell:hidden"
        />
      )}
      <aside
        ref={asideRef}
        style={width === null ? undefined : ({ "--sh-inspector-w": `${width}px` } as object)}
        id="inspector"
        aria-label="Inspector"
        className={cn(
          "flex min-h-0 flex-col bg-surface-1",
          // Docked column.
          "shell:relative shell:z-auto shell:shrink-0 shell:border-l shell:border-border",
          // Resizable; never more than half the window.
          "shell:w-[clamp(18rem,var(--sh-inspector-w,24rem),50vw)]",
          // Right sheet (600-900 px).
          "max-shell:fixed max-shell:inset-y-0 max-shell:right-0 max-shell:z-40 max-shell:w-[25rem] max-shell:max-w-[92vw]",
          "max-shell:border-l max-shell:border-border max-shell:transition-[transform,visibility] max-shell:duration-150",
          // Bottom sheet above the tab bar (< 600 px).
          "max-phone:inset-x-0 max-phone:top-auto max-phone:bottom-[calc(3.5rem+env(safe-area-inset-bottom))] max-phone:w-auto max-phone:max-w-none",
          tall
            ? "max-phone:h-[calc(100dvh-3rem-3.5rem-env(safe-area-inset-bottom))]"
            : "max-phone:h-[62dvh]",
          "max-phone:rounded-t-xl max-phone:border-t max-phone:border-l-0",
          open
            ? "max-shell:translate-x-0 max-shell:shadow-pop max-phone:translate-y-0"
            : "max-shell:invisible max-shell:translate-x-full max-phone:translate-x-0 max-phone:translate-y-full",
        )}
      >
        {docked && (
          <ResizeHandle
            label="Inspector width"
            axis="x"
            target={() => asideRef.current}
            min={288}
            max={() => window.innerWidth / 2}
            apply={(el, px) => el.style.setProperty("--sh-inspector-w", `${px}px`)}
            commit={(px) => {
              if (px === null) asideRef.current?.style.removeProperty("--sh-inspector-w");
              workspace.setSizes({ inspectorWidth: px });
            }}
            className="absolute inset-y-0 left-0"
          />
        )}
        <div className="flex h-10 shrink-0 items-center border-b border-border pr-1 pl-1 max-phone:h-12">
          {phoneUp ? (
            <TabStrip
              label="Inspector"
              tabs={tabs.map((t) => ({ id: t, label: INSPECTOR_LABEL[t], icon: tabIcon(t) }))}
              selected={tab}
              onSelect={setTab}
              tabId={tabId}
              panelId={PANEL_ID}
            />
          ) : (
            <h2 className="flex-1 truncate pl-3 text-sm font-semibold">{INSPECTOR_LABEL[tab]}</h2>
          )}
          {!docked && !phoneUp && (
            <IconButton
              label={tall ? "Show less of the panel" : "Show more of the panel"}
              className="max-phone:size-11"
              pressed={tall}
              onClick={() => setTall((t) => !t)}
            >
              <ChevronDownIcon className={tall ? undefined : "rotate-180"} />
            </IconButton>
          )}
          {!docked && (
            <IconButton
              label="Close inspector"
              size="sm"
              className="max-phone:size-11"
              onClick={close}
            >
              <CloseIcon />
            </IconButton>
          )}
        </div>
        <div
          id={PANEL_ID}
          role={phoneUp ? "tabpanel" : "region"}
          aria-labelledby={phoneUp ? tabId(tab) : undefined}
          aria-label={phoneUp ? undefined : INSPECTOR_LABEL[tab]}
          className={cn(
            "min-h-0 flex-1 overflow-x-hidden overscroll-contain",
            // The Decoders tab pins its cards and scrolls the log itself.
            tab === "decoders" || tab === "panels" ? "overflow-y-hidden" : "overflow-y-auto",
          )}
        >
          {open && <TabBody r={r} tab={tab} phoneUp={phoneUp} />}
        </div>
      </aside>
    </>
  );
}

function TabBody({ r, tab, phoneUp }: { r: Receiver; tab: InspectorTab; phoneUp: boolean }) {
  const [profilesOpen, setProfilesOpen] = useState(true);
  const perms = usePermissions();
  switch (tab) {
    case "receiver":
      return (
        <ReceiverPanel
          vfo={r.selected}
          loaded={r.vfoSnap.loaded}
          audio={r.audio}
          audioSnap={r.audioSnap}
          autoSquelch={r.autoSquelch}
          locked={r.locks.length > 0}
          claim={r.claim}
          centreHz={r.tuningSnap.display?.centerHz ?? null}
          showDemodulator={!phoneUp}
          digital={{ device: r.device, plugins: r.plugins }}
          device={r.device}
          deviceState={r.tuningSnap.state}
          sampleRateHz={r.tuningSnap.state?.sampleRate}
          onUpdate={(id, patch) => r.vfoCtl.update(id, patch)}
          onRemove={(id) => r.vfoCtl.remove(id)}
        />
      );
    case "bookmarks":
      return (
        <div className="h-full min-h-0 px-4 pt-3">
          <BookmarksPanel
            store={r.bookmarks}
            overlay={r.overlay}
            activeFreqHz={r.selected?.freqHz ?? null}
            onTune={r.tuneTo}
            onTuneNew={r.tuneNew}
            onAdd={r.startBookmark}
          />
        </div>
      );
    case "channels":
      return <ChannelsPanel r={r} />;
    case "scanner":
      return <ScannerPanel r={r} />;
    case "recordings":
      return <RecordingsPanel device={r.device} />;
    case "decoders":
      return (
        <DecodersTab
          vfos={r.vfoSnap.vfos}
          selectedId={r.selected?.id ?? null}
          audio={r.audio}
          audioSnap={r.audioSnap}
          events={r.decoderEvents}
          plugins={r.plugins}
          device={r.device}
          deviceState={r.tuningSnap.state}
          onUpdate={(id, patch) => r.vfoCtl.update(id, patch)}
          onTune={r.tuneTo}
        />
      );
    case "dab":
      return <DabPanel r={r} />;
    case "adsb":
      return <AdsbPanel r={r} />;
    case "weather":
      return <WeatherPanel r={r} />;
    case "panels":
      return <PanelsTab r={r} />;
    case "display":
      return (
        <>
          <Section title="Levels and zoom">
            <DisplayControls
              controller={r.levelController}
              info={r.info}
              viewActions={r.viewActions}
            />
          </Section>
          <Section title="Band plan">
            <BandPlanPanel store={r.overlay} />
          </Section>
        </>
      );
    case "source":
      return (
        <>
          <Section title="Source">
            <SourceSettings r={r} />
          </Section>
          {perms.canProfiles && (
            <Section title="Profiles" onOpenChange={setProfilesOpen}>
              <ProfilesPanel
                api={r.profileApi}
                device={r.device}
                doc={r.currentDoc}
                onState={r.applyDoc}
                onUnlock={r.unlock}
                connected={r.feed.status === "connected"}
                refreshSignal={String(profilesOpen)}
              />
            </Section>
          )}
          <Section title="Audio device">
            <AudioControls audio={r.audio} snapshot={r.audioSnap} />
          </Section>
        </>
      );
  }
}
