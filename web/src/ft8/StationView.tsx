// The "Stations" table of the FT8 / FT4 / WSPR decoders.

import { useState } from "react";
import { compassName } from "../adsb/geo";
import { ago } from "../digital/ago";
import { formatMhz } from "../decoders/events";
import { Badge, SegmentedControl, Toggle, cn } from "../ui";
import { sortStations, STATION_STALE_MS, type Station, type StationSort } from "./stations";

export const signed = (v: number): string => (v > 0 ? `+${v}` : String(v));

export function distanceText(s: Station): string {
  return s.distanceKm === null || s.bearing === null
    ? ""
    : `${Math.round(s.distanceKm)} km ${compassName(s.bearing)} ${Math.round(s.bearing)}°`;
}

const ROW =
  "grid grid-cols-[minmax(6rem,9rem)_3.5rem_3.5rem_4.5rem_3.5rem_10rem_6.5rem_minmax(0,1fr)] items-baseline gap-x-3 px-3 max-phone:grid-cols-[minmax(0,1fr)_3.5rem_3.5rem_6rem]";
const WIDE = "max-phone:hidden";

export function StationView({
  list,
  nowMs,
  wspr,
}: {
  list: readonly Station[];
  nowMs: number;
  wspr: boolean;
}) {
  const [sort, setSort] = useState<StationSort>("newest");
  const [cqOnly, setCqOnly] = useState(false);
  const shown = sortStations(cqOnly ? list.filter((s) => s.cq) : list, sort);
  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="station-view">
      <div className="flex flex-wrap items-center gap-3 px-3 pb-1.5">
        <SegmentedControl
          size="sm"
          aria-label="Sort stations by"
          value={sort}
          onChange={setSort}
          options={[
            { value: "newest", label: "Newest" },
            { value: "snr", label: "SNR" },
            { value: "distance", label: "Distance" },
          ]}
        />
        {!wspr && <Toggle label="CQ only" checked={cqOnly} onChange={setCqOnly} />}
        <span className="num text-xs text-fg-subtle">
          {shown.length} station{shown.length === 1 ? "" : "s"}
        </span>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto" role="table" aria-label="Stations heard">
        <div
          role="row"
          className={cn(
            ROW,
            "sticky top-0 z-10 border-b border-border bg-surface-1 py-1 text-[11px] font-semibold tracking-wider text-fg-subtle uppercase",
          )}
        >
          <span role="columnheader">Station</span>
          <span role="columnheader">Band</span>
          <span role="columnheader">SNR</span>
          <span role="columnheader" className={WIDE}>
            Offset
          </span>
          <span role="columnheader" className={WIDE}>
            Grid
          </span>
          <span role="columnheader" className={WIDE}>
            Distance
          </span>
          <span role="columnheader">Heard</span>
          <span role="columnheader" className={WIDE}>
            {wspr ? "Power · drift" : "Last message"}
          </span>
        </div>
        {shown.length === 0 && (
          <p role="status" className="px-3 py-2 text-sm text-fg-muted">
            {cqOnly && list.length > 0
              ? "No station is calling CQ right now."
              : "No station heard in the last 24 hours. Older decodes are in the log."}
          </p>
        )}
        {shown.map((s) => (
          <Row key={s.key} s={s} nowMs={nowMs} wspr={wspr} />
        ))}
      </div>
    </div>
  );
}

function Row({ s, nowMs, wspr }: { s: Station; nowMs: number; wspr: boolean }) {
  const last = wspr
    ? [
        s.powerDbm === null ? null : `${s.powerDbm} dBm`,
        s.drift === null ? null : `drift ${signed(s.drift)} Hz/min`,
      ]
        .filter((x) => x !== null)
        .join(" · ")
    : s.message;
  const badges = (
    <>
      {s.cq && <Badge tone="success">CQ</Badge>}
      {s.report !== null && <Badge tone="neutral">rpt {s.report}</Badge>}
      {s.signoff !== null && <Badge tone="accent">{s.signoff}</Badge>}
      {s.lowConfidence && (
        <Badge tone="warn" title="The decoder marked this as uncertain">
          low confidence
        </Badge>
      )}
      {s.apriori && (
        <Badge tone="neutral" title="Decoded with a-priori information">
          a-priori
        </Badge>
      )}
    </>
  );
  return (
    <div
      role="row"
      className={cn(
        ROW,
        "border-b border-border/60 py-1 text-sm",
        nowMs - s.lastMs > STATION_STALE_MS && "opacity-50",
      )}
    >
      <span role="cell" className="min-w-0 font-mono font-medium break-words text-fg">
        {s.callsign}
        <span className="hidden font-sans text-xs font-normal text-fg-muted max-phone:block">
          {[s.grid, distanceText(s)].filter(Boolean).join(" · ")}
        </span>
      </span>
      <span role="cell" className="num text-xs text-fg-muted">
        {s.band ?? "–"}
      </span>
      <span
        role="cell"
        className="num text-fg"
        title={s.bestSnr === null ? undefined : `best ${signed(s.bestSnr)} dB, ${s.count} decodes`}
      >
        {s.snr === null ? "–" : signed(s.snr)}
      </span>
      <span
        role="cell"
        className={cn("num text-xs text-fg-muted", WIDE)}
        title={s.offsetHz === null ? undefined : `audio offset ${formatMhz(s.offsetHz)} MHz`}
      >
        {s.offsetHz === null ? "" : `${s.offsetHz} Hz`}
      </span>
      <span role="cell" className={cn("num font-mono text-xs text-fg-muted", WIDE)}>
        {s.grid}
      </span>
      <span role="cell" className={cn("num text-xs text-fg-muted", WIDE)}>
        {distanceText(s)}
      </span>
      <span role="cell" className="text-xs text-fg-subtle">
        {ago(s.lastMs, nowMs)}
      </span>
      <span role="cell" className={cn("flex min-w-0 flex-wrap items-baseline gap-1", WIDE)}>
        <span className="min-w-0 truncate text-fg-muted">{last}</span>
        {badges}
      </span>
    </div>
  );
}
