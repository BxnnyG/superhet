import { lazy, Suspense, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { usePermissions } from "../auth/context";
import type { Receiver } from "../shell/useReceiver";
import { PHONE_QUERY, useMediaQuery } from "../shell/useMediaQuery";
import { usePanel } from "../workspace/context";
import { PanelControls } from "../workspace/PanelControls";
import {
  Alert,
  Badge,
  Button,
  EmptyState,
  IconButton,
  PlainButton,
  SearchIcon,
  SegmentedControl,
  Toggle,
  ChevronDownIcon,
  CloseIcon,
  ExpandIcon,
  cn,
} from "../ui";
import { StateBadge } from "../plugins/parts";
import type { SymbolKind } from "./symbols";
import { useMapConfig } from "../map/mapConfig";
import { countryOf, flagEmoji, operatorCode } from "./icao";
import type { DatabaseStatus, InfoCache } from "./info";
import { RangePanel } from "./RangePanel";
import { outline, sectorMax } from "./range";
import { useRange } from "./useRange";
import { AircraftDetails } from "./AircraftDetails";
import { FilterPopover, MapSettings } from "./MapControls";
import { NO_FILTER, passes, type AircraftFilter } from "./filters";
import { loadPrefs, savePrefs, type MapPrefs } from "./prefs";
import { symbolKind, SYMBOL_LABEL } from "./symbols";
import { loadUnits, saveUnits, unitNames, type UnitSystem } from "./units";
import {
  altitudeLegend,
  emergencyBadge,
  emergencyCode,
  emergencyOf,
  sourceName,
  formatAge,
  formatAlt,
  formatDistance,
  formatRssi,
  formatSpeed,
  formatTrack,
  label,
  matchesFilter,
  sortAircraft,
  tracked,
  type SortDir,
  type SortKey,
  type Tracked,
} from "./model";

// Leaflet is a chunk of its own: it is only fetched when somebody opens the map.
const AdsbMap = lazy(() => import("./AdsbMap").then((m) => ({ default: m.AdsbMap })));

/** Re-render every second so aircraft keep ageing and fading between two status polls. */
function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(id);
  }, [intervalMs]);
  return now;
}

const COLUMNS: readonly {
  key: SortKey | "type";
  title: string;
  /** Unit shown under the title, for the columns that have one. */
  unit?: "alt" | "speed" | "dist";
  align?: "right";
  /** Left out on phones (the ICAO address moves under the callsign); the sort menu keeps them. */
  wide?: true;
}[] = [
  { key: "callsign", title: "Callsign" },
  { key: "icao", title: "ICAO", wide: true },
  { key: "type", title: "Type", wide: true },
  { key: "alt", title: "Altitude", unit: "alt", align: "right" },
  { key: "speed", title: "Speed", unit: "speed", align: "right" },
  { key: "track", title: "Track", align: "right", wide: true },
  { key: "distance", title: "Distance", unit: "dist", align: "right" },
  { key: "rssi", title: "Signal", align: "right", wide: true },
  { key: "age", title: "Heard", align: "right", wide: true },
];

/**
 * The ADS-B view: a full-window overlay with the aircraft map and a sortable table next to it.
 * Aircraft the plugin has not heard for 60 s are gone; before that they fade out.
 */
export function AdsbView({ r }: { r: Receiver }) {
  const snap = useSyncExternalStore(r.adsb.subscribe, r.adsb.getSnapshot);
  const now = useNow();
  const [query, setQuery] = useState("");
  const [onlyPositions, setOnlyPositions] = useState(false);
  const [units, setUnitsState] = useState<UnitSystem>(() => loadUnits());
  const [prefs, setPrefsState] = useState<MapPrefs>(() => loadPrefs());
  const [filter, setFilter] = useState<AircraftFilter>(NO_FILTER);
  const [follow, setFollow] = useState(false);
  const setUnits = (u: UnitSystem) => {
    setUnitsState(u);
    saveUnits(u);
  };
  const setPrefs = (p: MapPrefs) => {
    setPrefsState(p);
    savePrefs(p);
  };
  const [sort, setSort] = useState<{ key: SortKey; dir: SortDir }>({ key: "age", dir: "asc" });
  // An aircraft named by another view (an ACARS message) opens the overlay selected.
  const [selected, setSelected] = useState<string | null>(() => r.adsb.getSnapshot().focus);
  useEffect(() => r.adsb.clearFocus(), [r.adsb]);
  const [fitSignal, setFitSignal] = useState(0);
  const [side, setSide] = useState<"aircraft" | "range">("aircraft");
  const [hours, setHours] = useState(24);
  const [showOutline, setShowOutline] = useState(false);
  const tiles = useMapConfig();
  const perms = usePermissions();
  // Floating or in its own window: the frame sizes it, and Escape does not close it.
  const framed = (usePanel()?.place ?? "dock") !== "dock";
  const [db, setDb] = useState<DatabaseStatus | null>(null);
  useEffect(() => {
    const ctrl = new AbortController();
    r.adsb.client.database(ctrl.signal).then(
      (status) => {
        if (!ctrl.signal.aborted) setDb(status);
      },
      () => {
        // The note is optional; the table works without it.
      },
    );
    return () => ctrl.abort();
  }, [r.adsb.client]);

  const status = snap.reply?.status ?? null;
  const all = useMemo(
    () => (status === null ? [] : tracked(status, snap.receivedAt, now)),
    [status, snap.receivedAt, now],
  );
  const infoVersion = useSyncExternalStore(r.adsb.info.subscribe, r.adsb.info.getSnapshot);
  // What the database and the emitter category say each aircraft is.
  const symbols = useMemo(() => {
    void infoVersion;
    return new Map(
      all.map((a) => {
        const info = r.adsb.info.aircraftInfo(a.icao);
        return [
          a.icao,
          symbolKind({
            typeCode: info?.typeCode,
            typeClass: info?.typeClass,
            wake: info?.wake,
            category: a.category,
            military: info?.military,
          }),
        ] as const;
      }),
    );
  }, [all, r.adsb.info, infoVersion]);
  const visible = useMemo(
    () =>
      all.filter((a) =>
        passes(
          a,
          {
            kind: symbols.get(a.icao) ?? "unknown",
            military: r.adsb.info.aircraftInfo(a.icao)?.military === true,
          },
          filter,
        ),
      ),
    [all, symbols, filter, r.adsb.info],
  );
  const shown = useMemo(
    () =>
      sortAircraft(
        visible.filter((a) => matchesFilter(a, query) && (!onlyPositions || a.lat !== null)),
        sort.key,
        sort.dir,
      ),
    [visible, query, onlyPositions, sort],
  );
  const onMap = useMemo(() => visible.filter((a) => a.lat !== null), [visible]);
  const emergencies = useMemo(() => all.filter((a) => emergencyOf(a) !== null), [all]);

  // Registration, type and airline from the local aircraft database, asked for in batches.
  const wanted = useMemo(
    () => ({
      icaos: all.map((a) => a.icao).sort(),
      operators: [...new Set(all.map((a) => operatorCode(a.callsign)).filter((c) => c !== null))],
    }),
    [all],
  );
  const wantedKey = `${wanted.icaos.join(",")}|${wanted.operators.join(",")}`;
  useEffect(() => {
    r.adsb.info.request(wanted.icaos, wanted.operators);
    // The key stands for the lists; a new array with the same content asks for nothing new.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [r.adsb.info, wantedKey]);
  // Range statistics: the coverage outline on the map and the Range tab.
  const device = snap.reply?.device ?? r.device;
  const range = useRange(r.adsb.client, device, hours, snap.instanceId !== null);
  const coverage = useMemo(
    () =>
      showOutline && range.data?.receiver
        ? outline(range.data.receiver, sectorMax(range.data.cells, null))
        : null,
    [showOutline, range.data],
  );
  const chosen = selected === null ? null : (all.find((a) => a.icao === selected) ?? null);

  const close = () => r.adsb.closeView();
  useEffect(() => {
    if (framed) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const field = e.target instanceof HTMLInputElement;
      if (!field) r.adsb.closeView();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [r.adsb, framed]);

  const toggleSort = (key: SortKey) =>
    setSort((s) =>
      s.key === key
        ? { key, dir: s.dir === "asc" ? "desc" : "asc" }
        : {
            key,
            dir:
              key === "callsign" || key === "icao" || key === "age" || key === "distance"
                ? "asc"
                : "desc",
          },
    );

  return (
    <div
      role="dialog"
      aria-label="ADS-B aircraft"
      data-testid="adsb-view"
      className={cn(
        "flex flex-col bg-surface-0 text-fg",
        framed
          ? "min-h-0 flex-1"
          : "fixed inset-0 z-40 pb-[env(safe-area-inset-bottom)] max-phone:z-[60]",
      )}
    >
      <header className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1.5 border-b border-border bg-surface-1 px-4 py-2 pt-[calc(0.5rem+env(safe-area-inset-top))] max-phone:gap-x-2 max-phone:px-3">
        <h2 className="text-sm font-semibold max-phone:order-1">ADS-B aircraft</h2>
        {snap.reply !== null && (
          <span className="max-phone:order-1">
            <StateBadge state={snap.reply.state} />
          </span>
        )}
        {/* Phones: this strip is a second row that scrolls sideways; wider screens flow it into
            the header. */}
        <div className="flex min-w-0 items-center gap-2 max-phone:order-3 max-phone:w-full max-phone:overflow-x-auto max-phone:pb-0.5 max-phone:whitespace-nowrap max-phone:[&>*]:shrink-0 phone:contents no-scrollbar">
          <div className="flex items-center gap-2 max-phone:order-6 phone:contents">
            {status !== null && (
              <>
                <Badge tone="accent" title="Aircraft heard in the last 60 seconds">
                  {all.length} aircraft
                </Badge>
                <Badge title="Aircraft with a known position (on the map)">
                  {onMap.length} on map
                </Badge>
                {status.messagesPerS !== null && (
                  <Badge title="Messages decoded per second">
                    {Math.round(status.messagesPerS)} msg/s
                  </Badge>
                )}
                {visible.length !== all.length && (
                  <Badge title="Aircraft hidden by the filter">
                    {all.length - visible.length} hidden
                  </Badge>
                )}
              </>
            )}
          </div>
          <div className="flex items-center gap-2 max-phone:order-1 phone:contents">
            {emergencies.map((a) => (
              <PlainButton
                key={a.icao}
                data-testid={`adsb-emergency-${a.icao}`}
                title={emergencyOf(a) ?? undefined}
                onClick={() => setSelected(a.icao)}
                className="shrink-0 rounded-full"
              >
                <Badge tone="danger" dot pulse>
                  {emergencyBadge(a)} {label(a)}
                </Badge>
              </PlainButton>
            ))}
          </div>
          <span className="flex-1 max-phone:hidden" />
          <label className="relative flex shrink-0 items-center max-phone:order-2">
            <span className="sr-only">Filter aircraft</span>
            <SearchIcon
              size={14}
              className="pointer-events-none absolute left-2.5 text-fg-subtle"
            />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Callsign, ICAO, squawk"
              className="focus-ring h-8 w-44 rounded-md border border-border bg-surface-0 pr-2 pl-8 text-sm placeholder:text-fg-subtle max-phone:h-11 max-phone:w-36 max-phone:text-base"
            />
          </label>
          <span className="shrink-0 max-phone:order-5">
            <Toggle
              checked={onlyPositions}
              onChange={setOnlyPositions}
              label="Only with position"
            />
          </span>
          <span className="flex shrink-0 max-phone:order-3">
            <FilterPopover filter={filter} onFilter={setFilter} units={units} />
          </span>
          <span className="flex shrink-0 max-phone:order-4">
            <MapSettings units={units} onUnits={setUnits} prefs={prefs} onPrefs={setPrefs} />
          </span>
        </div>
        <div className="flex items-center gap-2 max-phone:order-2 max-phone:ml-auto">
          <Button
            size="sm"
            variant="secondary"
            icon={<ExpandIcon />}
            className="max-phone:size-11 max-phone:px-0"
            onClick={() => setFitSignal((n) => n + 1)}
          >
            <span className="max-phone:sr-only">Fit map</span>
          </Button>
          {/* Floating or popped out, the frame has them. */}
          {!framed && <PanelControls />}
          <IconButton label="Close the ADS-B view" className="max-phone:size-11" onClick={close}>
            <CloseIcon />
          </IconButton>
        </div>
      </header>

      {snap.error !== null && (
        <Alert tone="warn" className="m-3 mb-0">
          {snap.error}
        </Alert>
      )}
      {status?.error != null && <Alert className="m-3 mb-0">{status.error}</Alert>}

      {snap.instanceId === null ? (
        <div className="flex flex-1 items-center justify-center p-6">
          <EmptyState title="ADS-B is not running">
            Start it from the ADS-B tab to see aircraft here.
          </EmptyState>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col md:flex-row">
          <div className="relative min-h-0 flex-1">
            <Suspense
              fallback={
                <p role="status" className="p-4 text-sm text-fg-muted">
                  Loading the map…
                </p>
              }
            >
              {tiles !== null && (
                <AdsbMap
                  aircraft={onMap}
                  receiver={status?.receiver ?? null}
                  selected={selected}
                  onSelect={setSelected}
                  fitSignal={fitSignal}
                  tiles={tiles}
                  symbols={symbols}
                  coverage={coverage}
                  units={units}
                  trails={r.adsb.trails}
                  trailMinutes={prefs.trailMinutes}
                  labels={prefs.labels}
                  rings={prefs.rings}
                  follow={follow && selected !== null}
                  onUserPan={() => setFollow(false)}
                />
              )}
            </Suspense>
            <Legend units={units} />
          </div>
          <section
            aria-label="Aircraft table"
            className={cn(
              "flex min-h-0 shrink-0 flex-col border-t border-border bg-surface-1 md:max-h-none md:border-t-0 md:border-l",
              framed ? "md:w-1/2" : "md:w-[44rem]",
              // Phones: one scroll for the whole panel (details, charts, table) instead of boxes in a box.
              "max-phone:overflow-y-auto max-phone:overscroll-contain",
              chosen !== null && side === "aircraft"
                ? "max-h-[78%] max-phone:max-h-[62%]"
                : "max-h-[45%]",
            )}
          >
            <div className="shrink-0 border-b border-border px-3 py-2 max-phone:sticky max-phone:top-0 max-phone:z-20 max-phone:bg-surface-1">
              <SegmentedControl
                aria-label="Side panel"
                size="sm"
                value={side}
                onChange={setSide}
                options={[
                  { value: "aircraft", label: "Aircraft" },
                  { value: "range", label: "Range" },
                ]}
              />
            </div>
            {side === "range" ? (
              <RangePanel
                api={r.adsb.client}
                device={device}
                range={range}
                hours={hours}
                onHours={setHours}
                canReset={perms.canUsePlugins}
                showOutline={showOutline}
                onShowOutline={setShowOutline}
                units={units}
              />
            ) : (
              <>
                {chosen !== null && (
                  <AircraftDetails
                    a={chosen}
                    units={units}
                    onClose={() => {
                      setSelected(null);
                      setFollow(false);
                    }}
                    follow={follow}
                    onFollow={setFollow}
                    info={r.adsb.info}
                    api={r.adsb.client}
                    series={r.adsb.series}
                    now={now}
                  />
                )}
                <div className="min-h-0 flex-1 overflow-auto max-phone:flex-none max-phone:overflow-visible">
                  {shown.length === 0 ? (
                    <p className="p-4 text-sm text-fg-muted" role="status">
                      {status === null || status.mode === "starting"
                        ? "Waiting for the decoder…"
                        : all.length === 0
                          ? "No aircraft heard yet. Check the antenna (1090 MHz) and the gain."
                          : "No aircraft match the filter."}
                    </p>
                  ) : (
                    <table className="w-full text-left text-xs tabular-nums">
                      <thead className="sticky top-0 z-10 bg-surface-1 text-fg-muted shadow-[0_1px_0_var(--border)] max-phone:static">
                        <tr>
                          {COLUMNS.map((c) => (
                            <th
                              key={c.key}
                              scope="col"
                              aria-sort={
                                sort.key === c.key
                                  ? sort.dir === "asc"
                                    ? "ascending"
                                    : "descending"
                                  : "none"
                              }
                              className={cn(
                                "px-2 py-1.5 font-medium max-phone:px-1.5",
                                c.align === "right" && "text-right",
                                c.wide && "max-phone:hidden",
                              )}
                            >
                              {c.key === "type" ? (
                                c.title
                              ) : (
                                <PlainButton
                                  onClick={() => toggleSort(c.key as SortKey)}
                                  className={cn(
                                    "inline-flex items-center gap-0.5 rounded px-0.5 hover:text-fg",
                                    sort.key === c.key && "text-fg",
                                  )}
                                  aria-label={`Sort by ${c.title}`}
                                >
                                  {c.title}
                                  {c.unit !== undefined && (
                                    <span className="font-normal text-fg-subtle">
                                      {" "}
                                      {unitNames(units)[c.unit]}
                                    </span>
                                  )}
                                  {sort.key === c.key && (
                                    <ChevronDownIcon
                                      size={12}
                                      className={sort.dir === "asc" ? "rotate-180" : undefined}
                                    />
                                  )}
                                </PlainButton>
                              )}
                            </th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {shown.map((a) => (
                          <Row
                            key={a.icao}
                            a={a}
                            info={r.adsb.info}
                            version={infoVersion}
                            units={units}
                            kind={symbols.get(a.icao) ?? "unknown"}
                            selected={a.icao === selected}
                            onSelect={() => setSelected(a.icao === selected ? null : a.icao)}
                          />
                        ))}
                      </tbody>
                    </table>
                  )}
                </div>
                {status?.truncated === true && (
                  <p className="border-t border-border px-3 py-1.5 text-[11px] text-fg-muted">
                    Showing the freshest {status.aircraft.length} of {status.total} aircraft.
                  </p>
                )}
                <DatabaseNote db={db} />
              </>
            )}
          </section>
        </div>
      )}
    </div>
  );
}

function Flag({ icao }: { icao: string }) {
  const country = countryOf(icao);
  if (country === null || country.code === "") return null;
  return (
    <span title={country.name} data-testid={`adsb-flag-${icao}`} className="mr-1">
      <span aria-hidden="true">{flagEmoji(country.code)}</span>
      <span className="sr-only">{country.name}</span>
    </span>
  );
}

function Row({
  a,
  selected,
  onSelect,
  info,
  units,
  kind,
}: {
  a: Tracked;
  selected: boolean;
  onSelect: () => void;
  info: InfoCache;
  units: UnitSystem;
  kind: SymbolKind;
  /** Re-renders the row when lookups arrive. */
  version: number;
}) {
  const known = info.aircraftInfo(a.icao);
  const operator = info.operatorInfo(operatorCode(a.callsign));
  const emergency = emergencyOf(a);
  const alt = formatAlt(a, units);
  const speed = formatSpeed(a.speedKt, units);
  const dist = formatDistance(a.distKm, units);
  return (
    <tr
      data-testid={`adsb-row-${a.icao}`}
      data-emergency={emergencyCode(a) ?? undefined}
      data-selected={selected || undefined}
      aria-selected={selected}
      onClick={onSelect}
      style={{ opacity: a.opacity }}
      className={cn(
        "cursor-pointer border-t border-border/60 hover:bg-surface-2",
        emergency !== null && "bg-danger-soft/60",
        selected && "bg-accent-soft hover:bg-accent-soft",
      )}
    >
      <td className="px-2 py-1.5 font-medium max-phone:px-1.5 max-phone:py-2">
        <PlainButton onClick={onSelect} className="rounded px-0.5 text-left">
          {label(a)}
          {a.lat === null && <span className="sr-only"> (no position)</span>}
        </PlainButton>
        {a.lat === null && (
          <span aria-hidden="true" className="ml-1 text-fg-subtle" title="No position yet">
            ·
          </span>
        )}
        {a.source !== null && sourceName(a.source) !== "ADS-B" && (
          <span className="ml-1 text-[10px] font-normal text-fg-muted" title="Message source">
            {sourceName(a.source)}
          </span>
        )}
        {emergency !== null && (
          <div className="text-[11px] font-semibold text-danger" title={emergency}>
            {emergencyBadge(a)}
            {a.squawk !== null && emergencyBadge(a) === a.squawk && " emergency"}
          </div>
        )}
        <div
          aria-hidden="true"
          className="font-mono text-[11px] font-normal text-fg-muted uppercase phone:hidden"
        >
          {a.icao}
          {known?.registration != null && ` · ${known.registration}`}
        </div>
        {operator !== null && (
          <div className="max-w-[9rem] truncate text-[11px] font-normal text-fg-muted">
            {operator.name}
          </div>
        )}
      </td>
      <td className="px-2 py-1.5 font-mono text-fg-muted max-phone:hidden">
        <Flag icao={a.icao} />
        <span className="uppercase">{a.icao}</span>
        {known?.registration != null && (
          <div className="text-[11px] text-fg">{known.registration}</div>
        )}
      </td>
      <td
        className="px-2 py-1.5 text-fg-muted max-phone:hidden"
        title={[known?.typeDesc, SYMBOL_LABEL[kind]].filter(Boolean).join(" \u00b7 ")}
      >
        {known?.typeCode ?? "–"}
      </td>
      <td className="px-2 py-1.5 text-right" title={alt.other === "" ? undefined : alt.other}>
        {alt.text}
      </td>
      <td className="px-2 py-1.5 text-right" title={speed.other === "" ? undefined : speed.other}>
        {speed.text}
      </td>
      <td className="px-2 py-1.5 text-right max-phone:hidden">{formatTrack(a.trackDeg)}</td>
      <td className="px-2 py-1.5 text-right" title={dist.other === "" ? undefined : dist.other}>
        {dist.text}
      </td>
      <td className="px-2 py-1.5 text-right text-fg-muted max-phone:hidden">{formatRssi(a)}</td>
      <td className="px-2 py-1.5 text-right text-fg-muted max-phone:hidden">{formatAge(a.ageS)}</td>
    </tr>
  );
}

/** Source and licence of the aircraft database (ODC-By asks for attribution where it is used). */
function DatabaseNote({ db }: { db: DatabaseStatus | null }) {
  if (db === null) return null;
  const d = db.database;
  return (
    <p
      data-testid="adsb-db-note"
      className="border-t border-border px-3 py-1.5 text-[11px] text-fg-muted"
    >
      {d === null ? (
        "No aircraft database imported: registration, type and airline are not shown. An admin can import one under Admin, ADS-B data."
      ) : (
        <>
          Aircraft data:{" "}
          <a href={d.sourceUrl} target="_blank" rel="noopener noreferrer" className="underline">
            {d.source}
          </a>
          , licence{" "}
          <a href={d.licenceUrl} target="_blank" rel="noopener noreferrer" className="underline">
            {d.licence}
          </a>
          . Flags from the ICAO address block.
        </>
      )}
    </p>
  );
}

function Legend({ units }: { units: UnitSystem }) {
  const phone = !useMediaQuery(PHONE_QUERY);
  const [open, setOpen] = useState(false);
  const entries = altitudeLegend(units);
  const list = (
    <ul
      aria-label="Altitude colours"
      className={cn(
        "flex flex-wrap gap-x-3 gap-y-1 rounded-lg border border-border bg-surface-1/90 px-2.5 py-1.5 text-[11px] text-fg-muted shadow-pop backdrop-blur",
        phone && "flex-col gap-y-1.5 py-2",
      )}
    >
      {entries.map(([color, text]) => (
        <li key={text} className="flex items-center gap-1.5">
          <span aria-hidden="true" className="size-2 rounded-full" style={{ background: color }} />
          {text}
        </li>
      ))}
    </ul>
  );
  // Phones: a small chip that opens the colour key; open, it sits over the map until closed.
  if (phone) {
    return (
      <div className="absolute bottom-6 left-3 z-[500] flex flex-col items-start gap-1.5">
        {open && list}
        <PlainButton
          aria-expanded={open}
          onClick={() => setOpen((o) => !o)}
          className="inline-flex h-11 items-center gap-2 rounded-full border border-border bg-surface-1/90 px-3 text-xs font-medium text-fg-muted shadow-pop backdrop-blur"
        >
          <span
            aria-hidden="true"
            className="h-2 w-8 rounded-full"
            style={{
              background: `linear-gradient(to right, ${entries.map(([c]) => c).join(", ")})`,
            }}
          />
          Altitude
        </PlainButton>
      </div>
    );
  }
  return <div className="pointer-events-none absolute bottom-6 left-3 z-[500]">{list}</div>;
}
