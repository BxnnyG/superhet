// The aggregated views some digital modes have next to their log: sensors (rtl_433), stations
// and map (FT8 / FT4 / WSPR), addresses (pagers). They cover every instance of the decoder on
// this device, so restarting a decoder or reloading the page does not empty them.

import { lazy, Suspense, useEffect, useMemo, useState, type ReactNode } from "react";
import { MAX_EVENTS, type DecoderEvent } from "../decoders/events";
import type { DecoderEventStore, EventSnapshot } from "../decoders/store";
import { ReceiverForm } from "../ft8/ReceiverForm";
import { StationView } from "../ft8/StationView";
import { stations } from "../ft8/stations";
import { useReceiver } from "../ft8/useReceiver";
import type { Ft8Mode } from "../ft8/model";
import { SensorView } from "../ism/SensorView";
import { PagerView } from "../pagers/PagerView";
import { SegmentedControl, type SegmentOption } from "../ui";
import type { DigitalMode } from "./modes";

const SpotMap = lazy(() => import("../ft8/SpotMap").then((m) => ({ default: m.SpotMap })));

type View = "sensors" | "stations" | "map" | "addresses" | "log";

const LOG: SegmentOption<View> = { value: "log", label: "Log" };
const WEAK: readonly SegmentOption<View>[] = [
  { value: "stations", label: "Stations" },
  { value: "map", label: "Map" },
  LOG,
];

/** The views of a mode, the first one the default; undefined for modes with only a log. */
export const OVERVIEWS: Partial<Record<DigitalMode["id"], readonly SegmentOption<View>[]>> = {
  ism: [{ value: "sensors", label: "Sensors" }, LOG],
  pocsag: [{ value: "addresses", label: "Addresses" }, LOG],
  ft8: WEAK,
  ft4: WEAK,
  wspr: WEAK,
};

/** How often "3 min ago" and the ageing are refreshed. */
const TICK_MS = 15_000;

/** Page through the history until it is complete or the in-memory cap is reached. */
function useHistory(store: DecoderEventStore, snap: EventSnapshot) {
  const more =
    snap.loaded &&
    !snap.loading &&
    snap.error === null &&
    snap.next !== null &&
    snap.events.length < MAX_EVENTS;
  useEffect(() => {
    if (more) void store.loadMore();
  }, [store, more, snap.events.length]);
}

interface Props {
  mode: DigitalMode;
  device: string;
  store: DecoderEventStore;
  snap: EventSnapshot;
  /** The log of this instance (or its empty state). */
  log: ReactNode;
}

export function Overview({ mode, device, store, snap, log }: Props) {
  useHistory(store, snap);
  const views = OVERVIEWS[mode.id] ?? [LOG];
  const [view, setView] = useState<View>(views[0]?.value ?? "log");
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(id);
  }, []);
  // A live event is newer than the last tick.
  const nowMs = Math.max(now, snap.events[0]?.tsMs ?? 0);
  if (snap.events.length === 0) return log;
  return (
    <>
      <div className="flex flex-wrap items-center gap-2 px-3 py-1.5">
        <SegmentedControl
          size="sm"
          aria-label={`${mode.label} view`}
          value={view}
          onChange={setView}
          options={views}
        />
      </div>
      {view === "log" && log}
      {view === "sensors" && <SensorView events={snap.events} nowMs={nowMs} />}
      {view === "addresses" && <PagerView events={snap.events} nowMs={nowMs} />}
      {(view === "stations" || view === "map") && (
        <WeakSignal
          mode={mode.id as Ft8Mode}
          device={device}
          events={snap.events}
          nowMs={nowMs}
          map={view === "map"}
        />
      )}
    </>
  );
}

function WeakSignal({
  mode,
  device,
  events,
  nowMs,
  map,
}: {
  mode: Ft8Mode;
  device: string;
  events: readonly DecoderEvent[];
  nowMs: number;
  map: boolean;
}) {
  const { receiver, save } = useReceiver(device);
  const list = useMemo(
    () => stations(events, mode, receiver, nowMs),
    [events, mode, receiver, nowMs],
  );
  return (
    <>
      {receiver === null && (
        <div className="px-3 pb-1.5">
          <ReceiverForm onSave={save} />
        </div>
      )}
      {map ? (
        <Suspense
          fallback={
            <p role="status" className="px-4 py-3 text-sm text-fg-muted">
              Loading the map…
            </p>
          }
        >
          <SpotMap stations={list} receiver={receiver} nowMs={nowMs} />
        </Suspense>
      ) : (
        <StationView list={list} nowMs={nowMs} wspr={mode === "wspr"} />
      )}
    </>
  );
}
