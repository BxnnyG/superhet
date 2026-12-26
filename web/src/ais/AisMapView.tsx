// The "Map" view of the AIS output: vessels on the map, a filterable list beside it and, for the
// selected vessel, a panel with everything the receiver and the MMSI tell about it. The view can be
// expanded to the whole screen (the dock is small). Lazy (digital/DigitalDock.tsx) so Leaflet only
// loads when the map is opened.

import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import type { AdsbStore } from "../adsb/store";
import type { DecoderEvent } from "../decoders/events";
import { ReceiverPrompt, useReceiverPosition } from "../map/receiver";
import { useMapConfig } from "../map/mapConfig";
import {
  Badge,
  Button,
  CloseIcon,
  ExpandIcon,
  IconButton,
  PlainButton,
  SegmentedControl,
  cn,
} from "../ui";
import { applyFilter, NO_FILTER, sortVessels, type SortKey, type VesselFilter } from "./filters";
import type { AisApi } from "./history";
import { displayName, inDistress, positioned, safetyTexts, vessels as buildVessels } from "./model";
import { SPEED_UNIT_LABEL, SPEED_UNITS, loadUnit, saveUnit, type SpeedUnit } from "./units";
import { VesselList } from "./VesselList";
import { VesselPanel } from "./VesselPanel";

const AisMap = lazy(() => import("./AisMap").then((m) => ({ default: m.AisMap })));

/** How often "heard 3 min ago" and the fading are refreshed. */
const TICK_MS = 15_000;
/** A safety text stays in the banner this long. */
const BANNER_MS = 30 * 60_000;

export function AisMapView({
  events,
  api,
  startExpanded = false,
  adsb,
}: {
  events: readonly DecoderEvent[];
  api?: AisApi;
  /** Open full screen (the dock is too small for the panel); closing it leaves the dock view. */
  startExpanded?: boolean;
  /** Knows the receiver position while ADS-B runs. */
  adsb?: AdsbStore;
}) {
  const [receiver, setReceiver] = useReceiverPosition(adsb);
  const tiles = useMapConfig();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(id);
  }, []);
  const [selected, setSelected] = useState<number | null>(null);
  const [fitSignal, setFitSignal] = useState(0);
  const [filter, setFilter] = useState<VesselFilter>(NO_FILTER);
  const [sort, setSort] = useState<SortKey>("recent");
  const [unit, setUnit] = useState<SpeedUnit>(() => loadUnit());
  const [expanded, setExpanded] = useState(startExpanded);
  const changeUnit = (u: SpeedUnit) => {
    setUnit(u);
    saveUnit(u);
  };
  useEffect(() => {
    if (!expanded) return;
    const onKey = (e: KeyboardEvent) => {
      // In a text field Escape belongs to the field (it clears a search box).
      if (e.key === "Escape" && !(e.target instanceof HTMLInputElement)) setExpanded(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [expanded]);

  // The full-screen view takes the focus and hands it back when it closes.
  const rootRef = useRef<HTMLDivElement>(null);
  const expandRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!expanded) return;
    const previous = document.activeElement;
    rootRef.current?.focus();
    return () => {
      // The Expand button is not there while expanded, so it is found again afterwards.
      const back =
        previous instanceof HTMLElement && previous !== document.body && previous.isConnected
          ? previous
          : // Read late on purpose: the button is a new element by then.
            // eslint-disable-next-line react-hooks/exhaustive-deps
            expandRef.current;
      back?.focus();
    };
  }, [expanded]);

  // The event log changes with every report; `now` only moves the fading along.
  const all = useMemo(() => buildVessels(events, now), [events, now]);
  const filtered = useMemo(() => applyFilter(all, filter), [all, filter]);
  const shown = useMemo(() => sortVessels(filtered, sort, receiver), [filtered, sort, receiver]);
  const distress = all.filter(inDistress);
  const texts = useMemo(
    () => safetyTexts(events).filter((t) => now - t.tsMs <= BANNER_MS),
    [events, now],
  );
  const nameOf = (mmsi: number) => {
    const v = all.find((x) => x.mmsi === mmsi);
    return v === undefined ? String(mmsi) : displayName(v);
  };
  const onMap = positioned(filtered).length;
  const chosen = all.find((v) => v.mmsi === selected) ?? null;

  // A row turning into the panel (and back) takes the focused element with it: put it back.
  const panelRef = useRef<HTMLDivElement>(null);
  const lastChosen = useRef<number | null>(null);
  const chosenMmsi = chosen?.mmsi ?? null;
  useEffect(() => {
    const previous = lastChosen.current;
    lastChosen.current = chosenMmsi;
    if (previous === chosenMmsi || document.activeElement !== document.body) return;
    if (chosenMmsi !== null) panelRef.current?.focus();
    else {
      const row = `[data-testid="ais-row-${previous}"]`;
      rootRef.current?.querySelector<HTMLElement>(row)?.focus();
    }
  }, [chosenMmsi]);

  return (
    <div
      ref={rootRef}
      tabIndex={-1}
      className={cn(
        "flex flex-col outline-none",
        expanded
          ? "fixed inset-0 z-40 bg-surface-0 pb-[env(safe-area-inset-bottom)] text-fg max-phone:z-[60]"
          : "h-[24rem] max-h-full min-h-48 flex-1",
      )}
      role={expanded ? "dialog" : undefined}
      aria-label={expanded ? "AIS vessels" : undefined}
      data-testid="ais-map-view"
    >
      {expanded && (
        <header className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1.5 border-b border-border bg-surface-1 px-4 py-2 pt-[calc(0.5rem+env(safe-area-inset-top))] max-phone:px-3">
          <h2 className="text-sm font-semibold">AIS vessels</h2>
          <Badge tone="accent" title="Vessels and stations heard in the last three hours">
            {all.length} heard
          </Badge>
          <Badge title="With a position (on the map)">{onMap} on map</Badge>
          <span className="flex-1" />
          <IconButton
            label="Close the full-screen view"
            className="max-phone:size-11"
            onClick={() => setExpanded(false)}
          >
            <CloseIcon />
          </IconButton>
        </header>
      )}
      {(distress.length > 0 || texts.length > 0) && (
        <ul
          aria-label="Distress and safety messages"
          className="max-h-24 shrink-0 overflow-y-auto"
          data-testid="ais-alerts"
        >
          {distress.map((v) => (
            <li key={`d${v.mmsi}`}>
              <PlainButton
                onClick={() => setSelected(v.mmsi)}
                className="focus-ring block w-full bg-danger px-3 py-1 text-left text-sm font-semibold text-white max-phone:min-h-11"
              >
                Distress: {displayName(v)} ({v.statusText ?? "safety beacon"})
              </PlainButton>
            </li>
          ))}
          {texts.map((t) => (
            <li key={`${t.from}-${t.dest}-${t.text}`}>
              <PlainButton
                onClick={() => setSelected(t.from)}
                className="focus-ring block w-full border-b border-border bg-warn/15 px-3 py-1 text-left text-sm break-words text-fg max-phone:min-h-11"
              >
                <span className="font-semibold">Safety message</span> from {nameOf(t.from)}
                {t.dest !== null && ` to ${nameOf(t.dest)}`}: {t.text}
              </PlainButton>
            </li>
          ))}
        </ul>
      )}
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
              <AisMap
                vessels={filtered}
                selected={selected}
                onSelect={setSelected}
                fitSignal={fitSignal}
                nowMs={now}
                tiles={tiles}
              />
            )}
          </Suspense>
          <div className="absolute top-2 right-2 z-[1000] flex items-center gap-1.5">
            <SegmentedControl
              size="sm"
              aria-label="Speed unit (map)"
              value={unit}
              onChange={changeUnit}
              options={SPEED_UNITS.map((u) => ({ value: u, label: SPEED_UNIT_LABEL[u] }))}
            />
            <Button size="sm" variant="secondary" onClick={() => setFitSignal((n) => n + 1)}>
              Fit
            </Button>
            {!expanded && (
              <Button
                size="sm"
                variant="secondary"
                icon={<ExpandIcon />}
                ref={expandRef}
                onClick={() => setExpanded(true)}
              >
                Expand
              </Button>
            )}
          </div>
          {onMap === 0 && (
            <p
              role="status"
              className="pointer-events-none absolute inset-x-0 bottom-6 z-[1000] mx-auto w-fit rounded-md border border-border bg-surface-1/90 px-3 py-1.5 text-sm text-fg-muted"
            >
              {all.length === 0
                ? "No vessel with a position heard yet."
                : "No vessel matches (or none has sent a position)."}
            </p>
          )}
        </div>
        <section
          aria-label="AIS vessels"
          className={cn(
            "flex min-h-0 shrink-0 flex-col border-t border-border bg-surface-1 md:max-h-none md:border-t-0 md:border-l",
            expanded ? "max-h-[55%] md:w-96" : "max-h-[50%] md:w-80",
          )}
        >
          {chosen !== null ? (
            <div
              ref={panelRef}
              tabIndex={-1}
              className="min-h-0 flex-1 overflow-y-auto outline-none"
            >
              <VesselPanel
                v={chosen}
                nowMs={now}
                unit={unit}
                onUnit={changeUnit}
                onClose={() => setSelected(null)}
                api={api}
                receiver={receiver}
              />
            </div>
          ) : (
            <>
              <ReceiverPrompt receiver={receiver} onSave={setReceiver} />
              <VesselList
                all={all}
                shown={shown}
                filter={filter}
                onFilter={setFilter}
                sort={sort}
                onSort={setSort}
                selected={selected}
                onSelect={setSelected}
                nowMs={now}
                unit={unit}
                receiver={receiver}
              />
            </>
          )}
        </section>
      </div>
    </div>
  );
}
