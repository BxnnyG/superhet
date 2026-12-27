import { lazy, Suspense, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { AdsbStore } from "../adsb/store";
import { usePermissions } from "../auth/context";
import { findAircraft, type AircraftRef } from "../datalink/model";
import { describeEvent } from "../decoders/render";
import { formatMhz, formatTime, type DecoderEvent } from "../decoders/events";
import { DecoderEventStore } from "../decoders/store";
import { describeHttpError } from "../http";
import type { PluginInstance } from "../plugins/api";
import { DrmNow } from "../drm/DrmNow";
import {
  DRM_LOG_KINDS,
  DRM_PLUGIN_ID,
  playingService,
  serviceName,
  type DrmStatus,
} from "../drm/model";
import { useDrmStatus } from "../drm/useDrmStatus";
import { DsdNow } from "../dsd/DsdNow";
import { DSD_CALL_END, DSD_PLUGIN_ID, sourceLabel, type DsdStatus } from "../dsd/model";
import { useDsdStatus } from "../dsd/useDsdStatus";
import { M17_CALL_END, M17_PLUGIN_ID, type M17Status } from "../m17/model";
import { TetraNow } from "../tetra/TetraNow";
import { TetraDetails, TetraViewTabs, type TetraTuning, type TetraView } from "../tetra/TetraViews";
import { tuneBlockReason } from "../vfo/tuneBlock";
import type { DeviceState } from "../spectrum/api";
import {
  TETRA_CALL_END,
  TETRA_PLUGIN_ID,
  TETRA_SDS,
  TETRA_STATUS,
  sourceLabel as tetraSourceLabel,
  type TetraStatus,
} from "../tetra/model";
import { useTetraStatus } from "../tetra/useTetraStatus";
import { NowTalking } from "../m17/NowTalking";
import { useM17Status } from "../m17/useM17Status";
import { InstanceFacts } from "../plugins/InstanceFacts";
import { InstanceSettings, hasSettings } from "../plugins/InstanceSettings";
import { useFlow, verdict } from "../plugins/liveness";
import { StateBadge } from "../plugins/parts";
import type { PluginStore } from "../plugins/store";
import {
  Alert,
  Badge,
  Button,
  ChevronDownIcon,
  PlainButton,
  RefreshIcon,
  SegmentedControl,
  StopIcon,
  cn,
  toasts,
} from "../ui";
import type { Vfo } from "../vfo/api";
import {
  DockArea,
  WorkspacePanel,
  usePanel,
  usePanelCompact,
  usePanelStatus,
  useWorkspace,
} from "../workspace";
import type { PanelTone } from "../workspace/store";
import { useLeaveDigitalOnAnalog } from "./actions";
import { digitalModeOfInstance, expectText, type DigitalMode } from "./modes";
import { Overview, OVERVIEWS } from "./Overview";

const AprsMapView = lazy(() => import("./AprsMapView").then((m) => ({ default: m.AprsMapView })));
const AisMapView = lazy(() => import("../ais/AisMapView").then((m) => ({ default: m.AisMapView })));

/** How often the dock asks the host for fresh counters. */
export const DOCK_POLL_MS = 1500;
/** Rows kept in the table. */
const MAX_ROWS = 200;
const OPEN_KEY = "superhet.digital-dock-open";

function readOpen(): boolean {
  try {
    return localStorage.getItem(OPEN_KEY) !== "0";
  } catch {
    return true;
  }
}

interface Props {
  plugins: PluginStore;
  device: string;
  vfos: readonly Vfo[];
  selectedId: number | null;
  /** Event store of the output table (tests inject one without a network). */
  createEvents?: (device: string) => DecoderEventStore;
  /** The ADS-B picture, so a datalink message can show the aircraft it is about on the map. */
  adsb?: AdsbStore;
  /** Tuning the selected receiver from a decoder's panel (TETRA neighbour cells). */
  tune?: { device: DeviceState | null; onTune: (freqHz: number) => void };
}

/**
 * The panels of the digital decoders: one per running decoder of the device, shown as tabs of the
 * dock below (or beside) the spectrum, floating over it or in an own window (workspace/). Each one
 * shows what its decoder says (a table of pages, packets or readings), whether it gets input, and
 * lets the user change its settings live. Selecting a receiver brings its decoder to the front.
 * It also stops a decoder whose receiver was switched back to an analog mode.
 *
 * Listeners and guests (who may see decoder output) get a read-only variant of the voice modes
 * (M17, DMR, dPMR, NXDN, TETRA): the call log and who is on the air for a running instance on
 * the device, with no start / stop / settings. The voice itself plays through the normal audio
 * mix.
 */
export function DigitalDock({
  plugins,
  device,
  vfos,
  selectedId,
  createEvents,
  adsb,
  tune,
}: Props) {
  const perms = usePermissions();
  const snap = useSyncExternalStore(plugins.subscribe, plugins.getSnapshot);
  useLeaveDigitalOnAnalog(plugins, device, vfos, perms.canUsePlugins ? snap.instances : []);
  const [workspace] = useWorkspace();
  const readOnly = !perms.canUsePlugins;
  const entries = decoderPanels(
    !readOnly
      ? runningDigital(snap.instances, device)
      : perms.canSeeDecoders
        ? listenableVoice(snap.instances, device)
        : [],
  );

  // The selected receiver's decoder comes to the front (also when it has just been started).
  const onSelected = entries.filter((e) => e.instance.vfo === selectedId).map((e) => e.id);
  const selectedKey = onSelected.join(" ");
  useEffect(() => {
    const ids = selectedKey === "" ? [] : selectedKey.split(" ");
    const tab = workspace.getSnapshot().dockTab;
    const first = ids[0];
    if (first !== undefined && (tab === null || !ids.includes(tab))) workspace.raise(first);
  }, [workspace, selectedKey]);

  return (
    <>
      <DockArea />
      {entries.map(({ id, mode, instance }) => {
        const detail = instance.vfo === null ? undefined : `VFO ${instance.vfo}`;
        return (
          <WorkspacePanel
            key={id}
            id={id}
            title={detail === undefined ? mode.label : `${mode.label} · ${detail}`}
            order={instance.vfo ?? 0}
            tab={{
              label: mode.label,
              detail,
              tone: STATE_TONE[instance.state],
              activity: instance.eventsOk,
            }}
            // Below 900 px the dock takes the height of its content. TETRA's tables and the
            // dashboards need more room than a log; `overflow-hidden`: a tall banner must never
            // paint over the bars below.
            narrowClass={
              mode.pluginId === TETRA_PLUGIN_ID
                ? "max-h-[62%] overflow-hidden"
                : OVERVIEWS[mode.id] === undefined
                  ? "max-h-[46%]"
                  : "max-h-[58%] max-phone:max-h-[78%]"
            }
          >
            <DockPanel
              key={instance.id}
              readOnly={readOnly}
              vfo={vfos.find((v) => v.id === instance.vfo) ?? null}
              mode={mode}
              instance={instance}
              plugins={plugins}
              device={device}
              createEvents={createEvents}
              adsb={adsb}
              tune={tune}
            />
          </WorkspacePanel>
        );
      })}
    </>
  );
}

const STATE_TONE: Record<PluginInstance["state"], PanelTone> = {
  starting: "warn",
  running: "success",
  backoff: "warn",
  error: "danger",
  stopped: "neutral",
};

type Decoder = { mode: DigitalMode; instance: PluginInstance };

/** The digital decoders of the device that are bound to a receiver. */
function runningDigital(instances: readonly PluginInstance[], device: string): Decoder[] {
  const out: Decoder[] = [];
  for (const instance of instances) {
    if (instance.device !== device || instance.vfo === null) continue;
    const mode = digitalModeOfInstance(instance);
    if (mode !== null) out.push({ mode, instance });
  }
  return out;
}

/** Panel ids that survive a restart of the decoder: plugin and receiver, not the instance. */
function decoderPanels(decoders: readonly Decoder[]): (Decoder & { id: string })[] {
  const used = new Set<string>();
  return decoders.map((d) => {
    let id = `decoder:${d.instance.pluginId}:${d.instance.vfo ?? "device"}`;
    if (used.has(id)) id = `${id}:${d.instance.id}`;
    used.add(id);
    return { ...d, id };
  });
}

const LISTENABLE_VOICE: ReadonlySet<string> = new Set([
  M17_PLUGIN_ID,
  DSD_PLUGIN_ID,
  TETRA_PLUGIN_ID,
]);

/** Voice decoders (with a call log) that run on the device, for the read-only dock. */
function listenableVoice(
  instances: readonly PluginInstance[],
  device: string,
): { mode: DigitalMode; instance: PluginInstance }[] {
  const out: { mode: DigitalMode; instance: PluginInstance }[] = [];
  for (const instance of instances) {
    if (instance.device !== device || instance.state === "stopped") continue;
    if (!LISTENABLE_VOICE.has(instance.pluginId)) continue;
    const mode = digitalModeOfInstance(instance);
    if (mode !== null) out.push({ mode, instance });
  }
  return out;
}

interface PanelProps {
  /** Listeners: no controls, no counters; the instance record carries no configuration. */
  readOnly: boolean;
  /** The receiver the decoder is bound to when the viewer is looking at it; null for listeners. */
  vfo: Vfo | null;
  mode: DigitalMode;
  instance: PluginInstance;
  plugins: PluginStore;
  device: string;
  createEvents: Props["createEvents"];
  adsb: Props["adsb"];
  tune: Props["tune"];
}

function DockPanel({
  readOnly,
  vfo,
  mode,
  instance,
  plugins,
  device,
  createEvents,
  adsb,
  tune,
}: PanelProps) {
  const perms = usePermissions();
  const [workspace] = useWorkspace();
  // Collapsing is a thing of the dock; a floating or popped-out panel is always open.
  const docked = (usePanel()?.place ?? "dock") === "dock";
  const [openState, setOpenState] = useState(readOpen);
  const open = openState || !docked;
  usePanelCompact(!open);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const flow = useFlow(instance);
  const state = verdict(instance, flow);
  // M17 only: who is on the air, polled from the plugin's status document.
  const m17 = useM17Status(mode.id === "m17" ? instance.id : null);
  const onAir = m17.stale ? null : m17.status.now;
  // DMR / dPMR / NXDN: the calls on the air, and whether the user-installed dsd-fme is there.
  const dsd = useDsdStatus(mode.pluginId === DSD_PLUGIN_ID ? instance.id : null);
  const dsdOnAir = dsd.stale ? undefined : dsd.status.now[0];
  const needsTool = !dsd.stale && dsd.status.tool.state === "missing";
  // DRM: the station on the air, and whether Dream is there.
  const drm = useDrmStatus(mode.pluginId === DRM_PLUGIN_ID ? instance.id : null);
  const drmStation = !drm.stale && drm.status.locked ? playingService(drm.status) : null;
  const drmNeedsTool =
    !drm.stale && (drm.status.tool.state === "missing" || drm.status.tool.state === "unsupported");
  // TETRA: the cell, the calls on the air, and whether tetra-rx and the user's ETSI codec are there.
  const tetra = useTetraStatus(mode.pluginId === TETRA_PLUGIN_ID ? instance.id : null);
  const tetraOnAir = tetra.stale ? undefined : tetra.status.now[0];
  const needsCodec =
    !tetra.stale &&
    (tetra.status.codec.state === "missing" || tetra.status.codec.state === "failed");

  const setOpen = (next: boolean) => {
    setOpenState(next);
    try {
      localStorage.setItem(OPEN_KEY, next ? "1" : "0");
    } catch {
      // Private mode: the panel opens again next time.
    }
  };

  // Fresh counters while the panel is on screen.
  useEffect(() => {
    const t = setInterval(() => {
      if (!document.hidden || workspace.hasVisibleWindow()) void plugins.refreshInstances();
    }, DOCK_POLL_MS);
    return () => clearInterval(t);
  }, [plugins, workspace]);

  usePanelStatus(`${formatMhz(vfo?.freqHz ?? instance.freqHz ?? 0)} MHz · ${instance.state}`);

  const act = async (what: "stop" | "restart") => {
    setBusy(true);
    try {
      if (what === "stop") await plugins.stopInstance(instance.id);
      else await plugins.restartInstance(instance.id);
    } catch (e) {
      toasts.push({
        tone: "warn",
        title: `Could not ${what} ${mode.label}`,
        body: describeHttpError(e),
        key: `dock-${what}-${instance.id}`,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <section
      aria-label={`${mode.label} decoder output`}
      data-testid="digital-dock"
      className="flex min-h-0 flex-1 flex-col bg-surface-1"
    >
      <header className="flex flex-wrap items-center gap-x-3 gap-y-1.5 px-3 py-2">
        {docked ? (
          <PlainButton
            aria-expanded={open}
            aria-label={open ? "Collapse decoder output" : "Expand decoder output"}
            onClick={() => setOpen(!open)}
            className="focus-ring inline-flex items-center gap-1.5 rounded-md text-sm font-semibold text-fg"
          >
            <ChevronDownIcon
              size={14}
              className={cn("transition-transform duration-150", !open && "-rotate-90")}
            />
            {mode.label}
          </PlainButton>
        ) : (
          <span className="text-sm font-semibold text-fg">{mode.label}</span>
        )}
        <span className="num text-xs text-fg-muted">
          {vfo !== null && `VFO ${vfo.id} · `}
          {formatMhz(vfo?.freqHz ?? instance.freqHz ?? 0)} MHz
        </span>
        <StateBadge state={instance.state} />
        {onAir !== null && (
          <Badge tone={onAir.encrypted === true ? "warn" : "success"} dot pulse>
            <span className="font-mono">{onAir.src}</span>
          </Badge>
        )}
        {needsTool && <Badge tone="warn">needs dsd-fme</Badge>}
        {drmNeedsTool && <Badge tone="warn">needs Dream</Badge>}
        {drmStation !== null && (
          <Badge tone="success" dot pulse>
            <span className="max-w-40 truncate">{serviceName(drmStation)}</span>
          </Badge>
        )}
        {mode.pluginId === TETRA_PLUGIN_ID &&
          !tetra.stale &&
          !tetra.status.dmoSync &&
          tetra.status.tool.state === "missing" && <Badge tone="warn">needs tetra-rx</Badge>}
        {mode.pluginId === TETRA_PLUGIN_ID && needsCodec && (
          <Badge tone="neutral" title="Signalling works; install the ETSI codec to hear voice">
            voice needs the ETSI codec
          </Badge>
        )}
        {tetraOnAir !== undefined && (
          <Badge tone={tetraOnAir.encrypted ? "warn" : "success"} dot pulse>
            <span className="font-mono">
              {tetraOnAir.talker !== null ? tetraOnAir.talker : tetraSourceLabel(tetraOnAir)}
            </span>
          </Badge>
        )}
        {dsdOnAir !== undefined && (
          <Badge tone={dsdOnAir.encrypted ? "warn" : "success"} dot pulse>
            <span className="font-mono">{sourceLabel(dsdOnAir)}</span>
          </Badge>
        )}
        <span className="ml-auto flex items-center gap-1.5">
          {!readOnly && hasSettings(instance.pluginId) && (
            <Button
              size="sm"
              variant="secondary"
              aria-expanded={settingsOpen}
              onClick={() => {
                setOpen(true);
                setSettingsOpen(!settingsOpen);
              }}
            >
              Settings
            </Button>
          )}
          {!readOnly && instance.state === "error" && (
            <Button
              size="sm"
              icon={<RefreshIcon size={12} />}
              disabled={busy}
              onClick={() => void act("restart")}
            >
              Restart
            </Button>
          )}
          {!readOnly && (
            <Button
              size="sm"
              variant="secondary"
              icon={<StopIcon size={12} />}
              disabled={busy}
              aria-label={`Stop ${mode.label}`}
              onClick={() => void act("stop")}
            >
              Stop
            </Button>
          )}
        </span>
      </header>
      {!readOnly && (
        <div className="px-3 pb-2">
          <InstanceFacts instance={instance} flow={flow} noun={mode.noun} />
        </div>
      )}
      {open && (
        <div
          // The dock has a fixed height: whatever does not fit scrolls (TETRA as a whole).
          className="flex min-h-0 flex-1 flex-col overflow-y-auto"
        >
          {!readOnly && settingsOpen && (
            <div className="max-h-48 overflow-y-auto border-t border-border px-3 py-3">
              <InstanceSettings instance={instance} store={plugins} />
            </div>
          )}
          <Output
            mode={mode}
            instance={instance}
            device={device}
            createEvents={createEvents}
            verdictText={state.text}
            verdictTone={state.tone}
            vfo={vfo}
            readOnly={readOnly}
            m17={mode.id === "m17" ? m17 : null}
            dsd={mode.pluginId === DSD_PLUGIN_ID ? dsd : null}
            drm={mode.pluginId === DRM_PLUGIN_ID ? drm : null}
            tetra={mode.pluginId === TETRA_PLUGIN_ID ? tetra : null}
            adsb={adsb}
            tetraTuning={
              mode.pluginId === TETRA_PLUGIN_ID && !readOnly && vfo !== null && tune !== undefined
                ? {
                    freqHz: vfo.freqHz,
                    blocked: (hz) => tuneBlockReason(perms, vfo, tune.device, hz),
                    onTune: tune.onTune,
                  }
                : null
            }
          />
        </div>
      )}
    </section>
  );
}

const COLUMNS: Record<DigitalMode["id"], readonly [string, string, string]> = {
  pocsag: ["Address", "Type", "Message"],
  aprs: ["Station", "Type · path", "Position · text"],
  ism: ["Sensor", "Channel", "Readings"],
  m17: ["Call", "CAN · encryption", "Duration · text · position"],
  dmr: ["Call", "Slot · colour code", "Duration · encryption"],
  dpmr: ["Call", "Colour code", "Duration · encryption"],
  nxdn: ["Call", "RAN", "Duration · encryption"],
  tetra: ["Call · message", "Channel · encryption", "Duration · text"],
  drm: ["Event", "Station", "Detail"],
  ais: ["Vessel", "MMSI · type", "Speed · course · destination"],
  acars: ["Aircraft", "Flight · label", "Text"],
  vdl2: ["Aircraft", "Flight · label", "Text"],
  lrpt: ["Event", "Satellite", "Detail"],
  ft8: ["Station", "SNR · offset · frequency", "Message"],
  ft4: ["Station", "SNR · offset · frequency", "Message"],
  wspr: ["Beacon", "SNR · offset · frequency", "Locator · power · drift"],
};

function Output({
  mode,
  instance,
  device,
  createEvents,
  verdictText,
  verdictTone,
  vfo,
  readOnly,
  m17,
  dsd,
  drm,
  tetra,
  adsb,
  tetraTuning,
}: {
  mode: DigitalMode;
  instance: PluginInstance;
  device: string;
  createEvents: Props["createEvents"];
  verdictText: string;
  verdictTone: "success" | "warn" | "danger" | "neutral" | "accent" | "info";
  vfo: Vfo | null;
  readOnly: boolean;
  /** M17 only: the plugin's status poll. */
  m17: { status: M17Status; stale: boolean } | null;
  /** DMR / dPMR / NXDN only: the plugin's status poll. */
  dsd: { status: DsdStatus; stale: boolean } | null;
  /** DRM only: the plugin's status poll. */
  drm: { status: DrmStatus; stale: boolean } | null;
  /** TETRA only: the plugin's status poll. */
  tetra: { status: TetraStatus; stale: boolean } | null;
  /** ACARS / VDL2: the ADS-B picture the messages are linked to. */
  adsb: AdsbStore | undefined;
  /** TETRA only: tuning to a neighbour cell; null when the viewer has no receiver to tune. */
  tetraTuning: TetraTuning | null;
}) {
  // A private event store for the panel: history of this plugin plus the live feed.
  const store = useMemo(
    () => createEvents?.(device) ?? new DecoderEventStore({ device }),
    [device, createEvents],
  );
  useEffect(() => {
    store.start();
    store.setFilter({ kinds: [], source: mode.pluginId, q: "" });
    return () => store.stop();
  }, [store, mode.pluginId]);
  const snap = useSyncExternalStore(store.subscribe, store.getSnapshot);
  // The call logs (M17, DMR / dPMR / NXDN) have one row per finished call; the call on the air is
  // in the banner.
  // TETRA adds its short messages and status values to the log.
  const logKinds: readonly string[] | null =
    m17 !== null
      ? [M17_CALL_END]
      : dsd !== null
        ? [DSD_CALL_END]
        : drm !== null
          ? DRM_LOG_KINDS
          : tetra !== null
            ? [TETRA_CALL_END, TETRA_SDS, TETRA_STATUS]
            : null;
  const rows = snap.events
    .filter(
      (e) => e.meta.instance === instance.id && (logKinds === null || logKinds.includes(e.kind)),
    )
    .slice(0, MAX_ROWS);
  const [h1, h2, h3] = COLUMNS[mode.id];
  const [view, setView] = useState<"list" | "map">("list");
  const [tetraView, setTetraView] = useState<TetraView>("log");
  const docked = (usePanel()?.place ?? "dock") === "dock";
  const hasMap = mode.id === "aprs" || mode.id === "ais";
  // Datalink messages that name an aircraft the ADS-B decoder currently sees get a button.
  const linkable = mode.id === "acars" || mode.id === "vdl2";
  const aircraftFor = useAircraftLinks(linkable ? adsb : undefined);
  const mapEvents = useMemo(
    () => (hasMap ? snap.events.filter((e) => e.meta.instance === instance.id) : []),
    [hasMap, snap.events, instance.id],
  );
  // Without counters (read-only view) only the lifecycle state says anything about the decoder.
  const problem = readOnly
    ? instance.state === "running"
      ? null
      : `The decoder is ${instance.state}.`
    : instance.state === "running" && verdictTone === "success"
      ? null
      : verdictText;
  const healthy = readOnly ? instance.state === "running" : verdictTone === "success";
  const log =
    rows.length === 0 ? (
      <div className="px-4 py-5 text-sm text-fg-muted" data-testid="dock-empty">
        <p className="font-medium text-fg">
          {dsd !== null && !dsd.stale && dsd.status.tool.state === "missing"
            ? "Waiting for dsd-fme"
            : drm !== null &&
                !drm.stale &&
                (drm.status.tool.state === "missing" || drm.status.tool.state === "unsupported")
              ? "Waiting for Dream"
              : tetra !== null &&
                  !tetra.stale &&
                  !tetra.status.dmoSync &&
                  tetra.status.tool.state === "missing"
                ? "Waiting for tetra-rx"
                : instance.state === "running"
                  ? "Listening…"
                  : "Waiting for the decoder"}
        </p>
        <p className="mt-1 max-w-prose">{expectText(mode, vfo?.freqHz ?? instance.freqHz)}</p>
        {!snap.loaded && <p className="mt-1 text-xs text-fg-subtle">Loading history…</p>}
      </div>
    ) : (
      <div
        className="min-h-0 flex-1 overflow-y-auto"
        role="table"
        aria-label={`${mode.label} output`}
      >
        <div
          role="row"
          className="sticky top-0 z-10 grid grid-cols-[4.5rem_minmax(7rem,12rem)_minmax(9rem,16rem)_minmax(0,1fr)] gap-x-3 border-b border-border bg-surface-1 px-3 py-1 text-[11px] font-semibold tracking-wider text-fg-subtle uppercase max-phone:grid-cols-[3.5rem_minmax(0,1fr)]"
        >
          <span role="columnheader">Time</span>
          <span role="columnheader">{h1}</span>
          <span role="columnheader" className="max-phone:hidden">
            {h2}
          </span>
          <span role="columnheader" className="max-phone:hidden">
            {h3}
          </span>
        </div>
        {rows.map((e) => (
          <Row key={e.id} event={e} aircraftFor={aircraftFor} />
        ))}
      </div>
    );

  return (
    <div
      className={cn(
        "flex flex-col border-t border-border",
        tetra === null ? "min-h-0 flex-1" : "shrink-0",
      )}
    >
      {problem !== null && (
        <Alert tone={verdictTone === "danger" ? "danger" : "warn"}>
          <p>{problem}</p>
          {instance.lastError !== null && instance.state !== "running" && (
            <p className="mt-1 break-words text-xs">{instance.lastError}</p>
          )}
        </Alert>
      )}
      {m17 !== null && (
        <NowTalking
          status={m17.status}
          stale={m17.stale}
          running={instance.state === "running" && healthy}
        />
      )}
      {tetra !== null && (
        <TetraNow
          status={tetra.status}
          stale={tetra.stale}
          running={instance.state === "running" && verdictTone === "success"}
          compact={tetraView !== "log"}
        />
      )}
      {drm !== null && (
        <DrmNow
          status={drm.status}
          stale={drm.stale}
          running={instance.state === "running" && healthy}
        />
      )}
      {dsd !== null && (
        <DsdNow
          status={dsd.status}
          stale={dsd.stale}
          running={instance.state === "running" && healthy}
        />
      )}
      {hasMap && rows.length > 0 && (
        <div className="flex items-center gap-2 px-3 py-1.5">
          <SegmentedControl
            size="sm"
            aria-label={`${mode.label} view`}
            value={view}
            onChange={setView}
            options={[
              { value: "list", label: "List" },
              { value: "map", label: "Map" },
            ]}
          />
        </div>
      )}
      {tetra !== null && (
        <TetraViewTabs status={tetra.status} value={tetraView} onChange={setTetraView} />
      )}
      {tetra !== null && tetraView !== "log" ? (
        <TetraDetails
          view={tetraView}
          status={tetra.status}
          stale={tetra.stale}
          tuning={tetraTuning}
        />
      ) : OVERVIEWS[mode.id] !== undefined ? (
        <Overview mode={mode} device={device} store={store} snap={snap} log={log} />
      ) : hasMap && view === "map" && rows.length > 0 ? (
        <Suspense
          fallback={
            <p role="status" className="px-4 py-3 text-sm text-fg-muted">
              Loading the map…
            </p>
          }
        >
          {mode.id === "ais" ? (
            // The vessel panel needs room: it opens full screen like the ADS-B view; closing it
            // leaves the small map in the dock.
            <AisMapView events={mapEvents} startExpanded={docked} adsb={adsb} />
          ) : (
            <AprsMapView events={mapEvents} adsb={adsb} />
          )}
        </Suspense>
      ) : (
        log
      )}
    </div>
  );
}

/**
 * `ref -> the ICAO address of that aircraft on the ADS-B map, or null`, for ACARS and VDL2 rows.
 * Re-evaluated when the ADS-B picture or the aircraft database lookups change.
 */
function useAircraftLinks(
  adsb: AdsbStore | undefined,
): ((ref: AircraftRef | null | undefined) => { icao: string; open: () => void } | null) | null {
  const snap = useSyncExternalStore(
    adsb?.subscribe ?? noSubscribe,
    adsb?.getSnapshot ?? noSnapshot,
  );
  useSyncExternalStore(adsb?.info.subscribe ?? noSubscribe, adsb?.info.getSnapshot ?? noVersion);
  const aircraft = snap?.reply?.status?.aircraft ?? [];
  // Registrations (for ACARS, which names no address) come from the imported aircraft database.
  const icaos = aircraft.map((a) => a.icao).join(",");
  useEffect(() => {
    if (adsb !== undefined && icaos !== "") adsb.info.request(icaos.split(","), []);
  }, [adsb, icaos]);
  if (adsb === undefined || aircraft.length === 0) return null;
  return (ref) => {
    if (ref === null || ref === undefined) return null;
    const hit = findAircraft(aircraft, (icao) => adsb.info.aircraftInfo(icao), ref);
    return hit === null ? null : { icao: hit.icao, open: () => adsb.openViewOn(hit.icao) };
  };
}

const noSubscribe = (): (() => void) => () => {};
const noSnapshot = (): undefined => undefined;
const noVersion = (): number => 0;

function Row({
  event,
  aircraftFor,
}: {
  event: DecoderEvent;
  aircraftFor: ReturnType<typeof useAircraftLinks>;
}) {
  const v = describeEvent(event);
  const onMap = aircraftFor === null ? null : aircraftFor(v.aircraft);
  return (
    <div
      role="row"
      className="grid grid-cols-[4.5rem_minmax(7rem,12rem)_minmax(9rem,16rem)_minmax(0,1fr)] items-baseline gap-x-3 border-b border-border/60 px-3 py-1 text-sm max-phone:grid-cols-[3.5rem_minmax(0,1fr)]"
    >
      <span
        role="cell"
        className="num text-xs text-fg-subtle"
        title={new Date(event.tsMs).toLocaleString()}
      >
        {formatTime(event.tsMs)}
      </span>
      <span
        role="cell"
        className={cn("min-w-0 truncate font-medium text-fg", v.mono && "font-mono")}
        title={v.headline}
      >
        {v.headline}
        <span className="hidden max-phone:block max-phone:font-normal max-phone:text-fg-muted max-phone:break-words">
          {v.detail}
        </span>
      </span>
      <span role="cell" className="flex min-w-0 flex-wrap gap-1 max-phone:hidden">
        {v.tags.map((t) => (
          <Badge key={t} tone="neutral">
            {t}
          </Badge>
        ))}
      </span>
      <span role="cell" className="min-w-0 break-words text-fg-muted max-phone:hidden">
        {v.detail}
        {v.link !== null && (
          <>
            {" "}
            <a
              href={v.link.href}
              target="_blank"
              rel="noopener noreferrer"
              className="text-accent underline-offset-2 hover:underline"
            >
              {v.link.label}
            </a>
          </>
        )}
        {onMap !== null && (
          <>
            {" "}
            <PlainButton
              onClick={onMap.open}
              title={`Show ${onMap.icao.toUpperCase()} on the ADS-B map`}
              className="focus-ring text-accent underline-offset-2 hover:underline"
            >
              On the ADS-B map
            </PlainButton>
          </>
        )}
      </span>
    </div>
  );
}
