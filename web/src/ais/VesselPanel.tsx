// The panel of the selected vessel, like the ADS-B aircraft panel: who it is (name, callsign, IMO,
// MMSI, flag from the MMSI's country digits), what it is (type, cargo class, size drawn as a hull),
// where it is going (destination, ETA, draught, status), how it moves (speed in the chosen unit,
// course, heading, rate of turn), the track coloured by speed, which messages were heard and when,
// what the decoder history knows ("seen before") and links to the public trackers. Everything
// comes from the receiver and from tables in this bundle: nothing is fetched from a third party
// (docs/plugins-ais.md says why there are no online photos).

import type { ReactNode } from "react";
import { compassName, distanceKm, type Point } from "../adsb/geo";
import { fromReceiver } from "../map/receiver";
import { formatCoords, mapLink } from "../decoders/render";
import { Badge, CloseIcon, IconButton, SegmentedControl } from "../ui";
import { HullOutline } from "./HullOutline";
import { inlandRows, metRows } from "./messageText";
import { useVesselHistory, type AisApi, type SeenHistory } from "./history";
import {
  SPEED_BANDS,
  cargoClassText,
  formatEta,
  messageTypeText,
  rateOfTurnText,
  trackKm,
} from "./info";
import { mmsiKind, flagOfMmsi } from "./mid";
import {
  GROUP_COLOR,
  GROUP_LABEL,
  displayName,
  formatSize,
  groupOf,
  heardAgo,
  inDistress,
  isBeaconTest,
  remoteSites,
  type Vessel,
} from "./model";
import { SPEED_UNITS, SPEED_UNIT_LABEL, speedLegend, speedText, type SpeedUnit } from "./units";

const CLASS_TEXT: Record<Vessel["cls"], string> = {
  A: "Class A transponder",
  B: "Class B transponder",
  base: "Base station",
  aton: "Aid to navigation",
  sar: "SAR aircraft",
};

/** Public trackers; plain links the user opens by choice (nothing is sent from here). */
export function trackerLinks(
  v: Pick<Vessel, "mmsi" | "imo" | "cls">,
): { name: string; href: string }[] {
  if (v.cls !== "A" && v.cls !== "B") return [];
  const mmsi = encodeURIComponent(String(v.mmsi));
  return [
    {
      name: "MarineTraffic",
      href: `https://www.marinetraffic.com/en/ais/details/ships/mmsi:${mmsi}`,
    },
    {
      name: "VesselFinder",
      href:
        v.imo === null
          ? `https://www.vesselfinder.com/?mmsi=${mmsi}`
          : `https://www.vesselfinder.com/vessels/details/${v.imo}`,
    },
    { name: "MyShipTracking", href: `https://www.myshiptracking.com/vessels/mmsi-${mmsi}` },
  ];
}

const dayText = (ms: number): string =>
  new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
const timeText = (ms: number): string =>
  new Date(ms).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

function ago(ms: number, nowMs: number): string {
  return heardAgo({ lastHeardMs: ms }, nowMs);
}

interface Row {
  name: string;
  value: ReactNode;
  /** Tooltip, e.g. the speed in the other unit. */
  title?: string;
}

function Rows({ rows }: { rows: (Row | null)[] }) {
  const shown = rows.filter((r): r is Row => r !== null);
  if (shown.length === 0) return null;
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-xs">
      {shown.map((r) => (
        <div key={r.name} className="contents">
          <dt className="text-fg-subtle">{r.name}</dt>
          <dd className="break-words text-fg tabular-nums" title={r.title}>
            {r.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

const row = (name: string, value: ReactNode | null, title?: string): Row | null =>
  value === null || value === "" ? null : { name, value, title };

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-1">
      <h4 className="text-[11px] font-medium tracking-wide text-fg-muted uppercase">{title}</h4>
      {children}
    </section>
  );
}

interface Props {
  v: Vessel;
  nowMs: number;
  unit: SpeedUnit;
  onUnit: (unit: SpeedUnit) => void;
  onClose: () => void;
  /** Where "seen before" is asked (tests pass their own). */
  api?: AisApi;
  /** Where the receiver stands, for distance and bearing. */
  receiver?: Point | null;
}

export function VesselPanel({ v, nowMs, unit, onUnit, onClose, api, receiver = null }: Props) {
  const group = groupOf(v);
  const color = GROUP_COLOR[group];
  const flag = flagOfMmsi(v.mmsi);
  const kind = mmsiKind(v.mmsi);
  const ship = v.cls === "A" || v.cls === "B";
  const speed = speedText(v.sogKn, unit);
  const coords = v.lat !== null && v.lon !== null ? formatCoords(v.lat, v.lon) : null;
  const osm = v.lat !== null && v.lon !== null ? mapLink(v.lat, v.lon) : null;
  const rot = rateOfTurnText(v.rotDegMin);
  const links = trackerLinks(v);
  const km = trackKm(v.track);
  const cargo = cargoClassText(v.shipType);
  const size = formatSize(v);
  const yesNo = (b: boolean | null, yes: string, no: string) => (b === null ? null : b ? yes : no);
  const sites = v.weather.filter((w) => metRows(w.data).length > 0);
  const away = new Set(remoteSites(v));
  const inland = inlandRows(v.inland);

  return (
    <div
      className="flex flex-col gap-3 border-b border-border px-3 py-2.5"
      data-testid="ais-details"
      aria-label={`Vessel ${displayName(v)}`}
      role="group"
    >
      <header className="flex items-start gap-2">
        <span
          aria-hidden="true"
          className="mt-1 size-2.5 shrink-0 rounded-full"
          style={{ background: color }}
        />
        <div className="min-w-0 flex-1">
          <h3 className="flex min-w-0 items-center gap-1.5 text-sm font-semibold text-fg">
            {flag !== null && flag.emoji !== "" && (
              <span aria-hidden="true" title={flag.country}>
                {flag.emoji}
              </span>
            )}
            <span className="truncate">{displayName(v)}</span>
          </h3>
          <p className="truncate text-xs text-fg-muted">
            {v.typeText ?? GROUP_LABEL[group]}
            {flag !== null && ` · ${flag.country}`}
          </p>
        </div>
        <IconButton label="Close details" size="sm" onClick={onClose}>
          <CloseIcon size={12} />
        </IconButton>
      </header>

      <div className="flex flex-wrap items-center gap-1.5">
        <Badge tone="accent">{CLASS_TEXT[v.cls]}</Badge>
        {inDistress(v) && <Badge tone="danger">Distress</Badge>}
        {isBeaconTest(v) && <Badge tone="warn">Beacon test</Badge>}
        {v.virtualAton === true && <Badge tone="warn">Virtual aid (not physically there)</Badge>}
        {v.offPosition === true && <Badge tone="danger">Off position</Badge>}
        {v.statusText !== null && <Badge title="Navigational status">{v.statusText}</Badge>}
        {v.destination !== null && <Badge title="Destination">to {v.destination}</Badge>}
      </div>

      {v.dims !== null && ship && (
        <div className="flex flex-col gap-1">
          <HullOutline dims={v.dims} color={color} />
          <p className="text-center text-[11px] text-fg-muted">
            {size}
            {!v.dims.exact && " · antenna position unknown"}
            {v.dims.exact &&
              ` · antenna ${Math.round(v.dims.bow)} m from the bow, ${Math.round(v.dims.stern)} m from the stern`}
          </p>
        </div>
      )}

      {v.safety.length > 0 && (
        <Section title="Safety messages">
          <ul className="flex flex-col gap-1 text-xs">
            {v.safety.map((t) => (
              <li
                key={`${t.from}-${t.tsMs}-${t.text}`}
                className="rounded-md bg-warn/15 px-2 py-1 break-words text-fg"
              >
                <span className="text-fg-muted">
                  {t.from === v.mmsi
                    ? t.dest === null
                      ? "Broadcast"
                      : `To ${t.dest}`
                    : `From ${t.from}`}
                  , {ago(t.tsMs, nowMs)}:
                </span>{" "}
                {t.text}
              </li>
            ))}
          </ul>
        </Section>
      )}

      {sites.map((w) => {
        const at = w.lat !== null && w.lon !== null ? { lat: w.lat, lon: w.lon } : null;
        // Data measured elsewhere is not the station's own weather: say where.
        const remote = away.has(w);
        const title =
          remote && at !== null
            ? `Weather at ${formatCoords(at.lat, at.lon) ?? "another site"}`
            : "Weather and water";
        return (
          <Section key={`${w.lat},${w.lon}`} title={title}>
            {remote && at !== null && (
              <p className="text-xs text-fg-muted">
                Measured away from this station
                {v.lat !== null &&
                  v.lon !== null &&
                  ` (${distanceKm({ lat: v.lat, lon: v.lon }, at).toFixed(1)} km)`}
                {receiver !== null && `, ${fromReceiver(receiver, at)} from the receiver`}
              </p>
            )}
            <Rows rows={metRows(w.data).map(([name, value]) => row(name, value))} />
          </Section>
        );
      })}

      {(inland.length > 0 || v.persons !== null) && (
        <Section title="Binary messages">
          <Rows
            rows={[
              ...inland.map(([name, value]) => row(name, value)),
              row("Persons on board", v.persons === null ? null : String(v.persons)),
            ]}
          />
        </Section>
      )}

      <Section title="Identity">
        <Rows
          rows={[
            row("Name", v.name),
            row("Callsign", v.callsign),
            row("IMO", v.imo === null ? null : String(v.imo)),
            row("MMSI", String(v.mmsi)),
            row(
              "Flag",
              flag === null
                ? null
                : `${flag.emoji === "" ? "" : `${flag.emoji} `}${flag.country} (${flag.code}, MID ${flag.mid})`,
              "From the three country digits of the MMSI: the registry of the transponder",
            ),
            row("Station", kind.text),
            row("Mother ship (MMSI)", v.mothershipMmsi === null ? null : String(v.mothershipMmsi)),
            row("Type", v.typeText),
            row("Cargo", cargo),
            ship ? null : row("Size", size),
          ]}
        />
      </Section>

      {ship && (v.destination !== null || v.eta !== null || v.draughtM !== null) && (
        <Section title="Voyage">
          <Rows
            rows={[
              row("Destination", v.destination),
              row("ETA", formatEta(v.eta)),
              row("Draught", v.draughtM === null ? null : `${v.draughtM} m`),
            ]}
          />
        </Section>
      )}

      {v.cls !== "base" && v.cls !== "aton" && (
        <Section title="Movement">
          <Rows
            rows={[
              row("Speed", speed?.text ?? null, speed?.other),
              row(
                "Course",
                v.cogDeg === null ? null : `${Math.round(v.cogDeg)}° ${compassName(v.cogDeg)}`,
              ),
              row(
                "Heading",
                v.headingDeg === null ? null : `${v.headingDeg}° ${compassName(v.headingDeg)}`,
              ),
              row("Rate of turn", rot),
              row("Altitude", v.altitudeM === null ? null : `${v.altitudeM} m`),
              row("Special manoeuvre", yesNo(v.maneuver, "Engaged", "Not engaged")),
            ]}
          />
        </Section>
      )}

      <Section title="Position">
        <Rows
          rows={[
            row("Position", coords),
            row(
              "From receiver",
              v.lat === null || v.lon === null
                ? null
                : fromReceiver(receiver, { lat: v.lat, lon: v.lon }),
            ),
            row("Accuracy", yesNo(v.accuracyHigh, "Better than 10 m", "Worse than 10 m")),
            row("Integrity check (RAIM)", yesNo(v.raim, "In use", "Not in use")),
            row("Position device", v.epfd),
            row(
              "Position age",
              v.lastPositionMs === null ? null : ago(v.lastPositionMs, nowMs),
              v.lastPositionMs === null ? undefined : new Date(v.lastPositionMs).toLocaleString(),
            ),
            row(
              "Track",
              v.track.length > 1 ? `${v.track.length} positions, ${km.toFixed(1)} km` : null,
            ),
          ]}
        />
        {v.track.length > 1 && <SpeedLegend unit={unit} onUnit={onUnit} />}
        {v.track.length <= 1 && (
          <div className="flex items-center gap-2 text-xs text-fg-muted">
            <span>Speed unit</span>
            <UnitSwitch unit={unit} onUnit={onUnit} />
          </div>
        )}
      </Section>

      <Section title="Reception">
        <Rows
          rows={[
            row("Station time (UTC)", v.utc),
            row(
              "Signal level",
              v.signalDb === null ? null : `${v.signalDb} dB`,
              "Relative to the receiver's full scale, not calibrated",
            ),
            row("AIS version", v.aisVersion === null ? null : String(v.aisVersion)),
            row("Last heard", ago(v.lastHeardMs, nowMs), new Date(v.lastHeardMs).toLocaleString()),
            row(
              "First heard here",
              `${dayText(v.firstHeardMs)} ${timeText(v.firstHeardMs)}`,
              "The oldest event of the history this view has loaded",
            ),
            row(
              "Events",
              `${v.reports} report${v.reports === 1 ? "" : "s"}${v.messages === null ? "" : `, ${v.messages} messages decoded`}`,
              "The decoder writes one event per vessel at most every event_interval_s",
            ),
          ]}
        />
        {v.msgTypes.length > 0 && (
          <ul aria-label="Message types heard" className="flex flex-wrap gap-1">
            {v.msgTypes.map((t) => (
              <li key={t}>
                <Badge title={messageTypeText(t)}>Type {t}</Badge>
              </li>
            ))}
          </ul>
        )}
      </Section>

      <SeenBefore v={v} nowMs={nowMs} api={api} />

      {(links.length > 0 || osm !== null) && (
        <Section title="Elsewhere">
          <ul className="flex flex-wrap gap-x-3 gap-y-1 text-xs">
            {osm !== null && (
              <li>
                <ExternalLink href={osm.href}>OpenStreetMap</ExternalLink>
              </li>
            )}
            {links.map((l) => (
              <li key={l.name}>
                <ExternalLink href={l.href}>{l.name}</ExternalLink>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}

function ExternalLink({ href, children }: { href: string; children: ReactNode }) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      className="focus-ring text-accent hover:underline"
    >
      {children}
    </a>
  );
}

function UnitSwitch({ unit, onUnit }: { unit: SpeedUnit; onUnit: (u: SpeedUnit) => void }) {
  return (
    <SegmentedControl
      size="sm"
      aria-label="Speed unit"
      value={unit}
      onChange={onUnit}
      options={SPEED_UNITS.map((u) => ({ value: u, label: SPEED_UNIT_LABEL[u] }))}
    />
  );
}

/** The colours of the selected vessel's track, with the unit switch. */
function SpeedLegend({ unit, onUnit }: { unit: SpeedUnit; onUnit: (u: SpeedUnit) => void }) {
  const legend = speedLegend(unit);
  return (
    <div className="flex flex-col gap-1.5" data-testid="ais-legend">
      <div className="flex items-center gap-2 text-xs text-fg-muted">
        <span>Track coloured by speed</span>
        <span className="ml-auto">
          <UnitSwitch unit={unit} onUnit={onUnit} />
        </span>
      </div>
      <ul className="flex flex-wrap gap-x-2.5 gap-y-0.5 text-[11px] text-fg-muted">
        {legend.map((band, i) => (
          <li key={SPEED_BANDS[i]?.fromKn} className="flex items-center gap-1">
            <span
              aria-hidden="true"
              className="inline-block h-1 w-3 rounded-full"
              style={{ background: band.color }}
            />
            {band.label}
          </li>
        ))}
      </ul>
    </div>
  );
}

function SeenBefore({ v, nowMs, api }: { v: Vessel; nowMs: number; api?: AisApi }) {
  const load = useVesselHistory(v.mmsi, api);
  return (
    <Section title="Seen before">
      <div className="text-xs tabular-nums" data-testid="ais-seen">
        {load.status === "loading" && <p className="text-fg-muted">Checking the history…</p>}
        {load.status === "error" && (
          <p className="text-fg-muted">History unavailable: {load.message}</p>
        )}
        {load.status === "ready" && load.data === null && (
          <p className="text-fg-muted">
            Not in the decoder history yet: the first time this receiver hears it, or the history
            does not reach back that far.
          </p>
        )}
        {load.status === "ready" && load.data !== null && <SeenText h={load.data} nowMs={nowMs} />}
      </div>
    </Section>
  );
}

function SeenText({ h, nowMs }: { h: SeenHistory; nowMs: number }) {
  return (
    <div className="flex flex-col gap-0.5">
      <p>
        First heard {dayText(h.firstMs)} {timeText(h.firstMs)} ({ago(h.firstMs, nowMs)}), last{" "}
        {dayText(h.lastMs)} {timeText(h.lastMs)} ({ago(h.lastMs, nowMs)}).
      </p>
      <p>
        {h.events} history {h.events === 1 ? "entry" : "entries"} on {h.days}{" "}
        {h.days === 1 ? "day" : "days"}.
      </p>
      {h.names.length > 0 && (
        <p>Heard as {h.names.map((n) => `${n.name} (${n.events})`).join(", ")}.</p>
      )}
    </div>
  );
}
