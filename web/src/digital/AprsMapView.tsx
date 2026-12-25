// The "Map" view of the APRS output: stations on the map, a list beside it, details of the
// selected station. Lazy (digital/DigitalDock.tsx) so Leaflet only loads when the map is opened.

import { lazy, Suspense, useEffect, useMemo, useState } from "react";
import type { DecoderEvent } from "../decoders/events";
import { aprsSymbolName, formatCoords, mapLink } from "../decoders/render";
import type { AdsbStore } from "../adsb/store";
import type { Point } from "../adsb/geo";
import { useMapConfig } from "../map/mapConfig";
import { fromReceiver, ReceiverPrompt, useReceiverPosition } from "../map/receiver";
import { Badge, Button, CloseIcon, IconButton, PlainButton, cn } from "../ui";
import { ambiguityText, phgText, telemetryRows, weatherRows, type Row } from "./aprsText";
import {
  aprsEmergencies,
  aprsStations,
  heardAgo,
  stationOpacity,
  type AprsStation,
} from "./aprsStations";

const AprsMap = lazy(() => import("./AprsMap").then((m) => ({ default: m.AprsMap })));

/** How often "heard 3 min ago" and the fading are refreshed. */
const TICK_MS = 15_000;

export function AprsMapView({
  events,
  adsb,
}: {
  events: readonly DecoderEvent[];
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
  const [selected, setSelected] = useState<string | null>(null);
  const [fitSignal, setFitSignal] = useState(0);
  // The event log changes with every packet; `now` only moves the fading along.
  const stations = useMemo(() => aprsStations(events, now), [events, now]);
  const chosen = stations.find((s) => s.id === selected) ?? null;
  const emergencies = useMemo(() => aprsEmergencies(events, now), [events, now]);

  return (
    <div
      className="flex h-[22rem] max-h-full min-h-48 flex-1 flex-col md:flex-row"
      data-testid="aprs-map-view"
    >
      <div className="relative min-h-0 flex-1">
        <Suspense
          fallback={
            <p role="status" className="p-4 text-sm text-fg-muted">
              Loading the map…
            </p>
          }
        >
          {tiles !== null && (
            <AprsMap
              stations={stations}
              selected={selected}
              onSelect={setSelected}
              fitSignal={fitSignal}
              nowMs={now}
              tiles={tiles}
            />
          )}
        </Suspense>
        <div className="absolute top-2 right-2 z-[1000]">
          <Button size="sm" variant="secondary" onClick={() => setFitSignal((n) => n + 1)}>
            Fit
          </Button>
        </div>
        {stations.length === 0 && (
          <p
            role="status"
            className="pointer-events-none absolute inset-x-0 bottom-6 z-[1000] mx-auto w-fit rounded-md border border-border bg-surface-1/90 px-3 py-1.5 text-sm text-fg-muted"
          >
            No station with a position heard yet.
          </p>
        )}
      </div>
      <section
        aria-label="APRS stations"
        className="flex max-h-[50%] min-h-0 shrink-0 flex-col border-t border-border bg-surface-1 md:max-h-none md:w-80 md:border-t-0 md:border-l"
      >
        {emergencies.map((s) => (
          <PlainButton
            key={s.id}
            // Without a position there are no details to open; the banner says what was sent.
            onClick={() => setSelected(Number.isNaN(s.lat) ? null : s.id)}
            className="focus-ring shrink-0 bg-danger px-3 py-1.5 text-left text-sm font-semibold text-white max-phone:min-h-11"
            data-testid="aprs-emergency"
          >
            Emergency: <span className="num">{s.id}</span> · {heardAgo(s, now)}
            {Number.isNaN(s.lat) && (
              <span className="block font-normal break-words">
                No position{s.status !== null && `: ${s.status}`}
              </span>
            )}
          </PlainButton>
        ))}
        {chosen !== null ? (
          <div className="min-h-0 flex-1 overflow-y-auto">
            <Details s={chosen} nowMs={now} receiver={receiver} onClose={() => setSelected(null)} />
          </div>
        ) : null}
        {chosen === null && <ReceiverPrompt receiver={receiver} onSave={setReceiver} />}
        <ul className={cn("min-h-0 flex-1 overflow-y-auto", chosen !== null && "hidden")}>
          {stations.map((s) => (
            <li key={s.id}>
              <PlainButton
                aria-pressed={s.id === selected}
                onClick={() => setSelected(s.id === selected ? null : s.id)}
                className={cn(
                  "focus-ring flex w-full items-baseline gap-2 border-b border-border/60 px-3 py-1.5 text-left text-sm hover:bg-surface-2",
                  s.id === selected && "bg-accent-soft",
                )}
                style={{ opacity: stationOpacity(s, now) }}
              >
                <span className="num font-medium text-fg">{s.id}</span>
                {s.emergencyMs !== null && <Badge tone="danger">Emergency</Badge>}
                <span className="ml-auto text-xs text-fg-subtle">
                  {receiver !== null && <span className="num">{fromReceiver(receiver, s)} · </span>}
                  {heardAgo(s, now)}
                </span>
              </PlainButton>
            </li>
          ))}
        </ul>
      </section>
    </div>
  );
}

/** The symbol's name with its code, e.g. "car (/>)". */
function symbolTitle(symbol: string | null): string | null {
  if (symbol === null) return null;
  const name = aprsSymbolName(symbol);
  return name === null ? symbol : `${name} (${symbol})`;
}

function Rows({ rows }: { rows: readonly (Row | [string, string | null])[] }) {
  return (
    <dl className="mt-1 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-xs">
      {rows.map(([k, v], i) =>
        v === null ? null : (
          <div key={`${k}${i}`} className="contents">
            <dt className="text-fg-subtle">{k}</dt>
            <dd className="break-words text-fg tabular-nums">{v}</dd>
          </div>
        ),
      )}
    </dl>
  );
}

function Section({ title, rows }: { title: string; rows: readonly Row[] }) {
  if (rows.length === 0) return null;
  return (
    <section aria-label={title} className="mt-2">
      <h4 className="text-[11px] font-medium tracking-wide text-fg-muted uppercase">{title}</h4>
      <Rows rows={rows} />
    </section>
  );
}

function Details({
  s,
  nowMs,
  receiver,
  onClose,
}: {
  s: AprsStation;
  nowMs: number;
  receiver: Point | null;
  onClose: () => void;
}) {
  const coords = formatCoords(s.lat, s.lon);
  const link = mapLink(s.lat, s.lon);
  const rows: [string, string | null][] = [
    ["Heard", `${heardAgo(s, nowMs)} · ${s.packets} packet${s.packets === 1 ? "" : "s"}`],
    ["Position", coords],
    ["From receiver", fromReceiver(receiver, s)],
    ["Precision", ambiguityText(s.ambiguity)],
    ["Symbol", symbolTitle(s.symbol)],
    ["Device", s.device],
    ["Sent by", s.via],
    ["Gateway", s.gateway],
    ["Mic-E", s.miceStatus],
    ["Status", s.status],
    ["Locator", s.grid],
    [
      "Speed",
      s.speedKn === null ? null : `${Math.round(s.speedKn * 18.52) / 10} km/h (${s.speedKn} kn)`,
    ],
    ["Course", s.course === null ? null : `${s.course}°`],
    ["Altitude", s.altitudeM === null ? null : `${s.altitudeM} m`],
    ["Station", phgText(s.phg)],
    ["Range", s.rangeKm === null ? null : `${s.rangeKm} km`],
    ["Via", s.path.length === 0 ? null : s.path.join(", ")],
    ["Comment", s.comment],
    ["Track", s.track.length > 1 ? `${s.track.length} positions` : null],
  ];
  return (
    <div className="border-b border-border px-3 py-2" data-testid="aprs-details">
      <div className="flex items-center gap-2">
        <h3 className="num text-sm font-semibold text-fg">{s.id}</h3>
        {s.emergencyMs !== null && <Badge tone="danger">Emergency</Badge>}
        {!s.live && <span className="text-xs text-fg-subtle">(removed)</span>}
        <IconButton label="Close details" size="sm" className="ml-auto" onClick={onClose}>
          <CloseIcon size={12} />
        </IconButton>
      </div>
      <Rows rows={rows} />
      <Section title="Weather" rows={weatherRows(s.weather?.data)} />
      <Section title="Telemetry" rows={telemetryRows(s.telemetry?.data, s.telemetryDef)} />
      <Section
        title="Messages"
        rows={s.messages.map((m): Row => [`${m.dir === "out" ? "to" : "from"} ${m.peer}`, m.text])}
      />
      {link !== null && (
        <a
          href={link.href}
          target="_blank"
          rel="noopener noreferrer"
          className="focus-ring mt-1 inline-block text-xs text-accent hover:underline"
        >
          {link.label}
        </a>
      )}
    </div>
  );
}
