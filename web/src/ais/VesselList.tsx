// The vessel list beside the AIS map: a search box, filters for the type and for moving or moored
// vessels, a sort order and one row per vessel (name, flag, type, destination, speed, age). Pure
// view: the filter state and the selection belong to AisMapView.

import type { Point } from "../adsb/geo";
import { fromReceiver } from "../map/receiver";
import { Badge, SearchIcon, PlainButton, Select, cn } from "../ui";
import {
  GROUP_ORDER,
  GROUP_SHORT,
  MOTION_LABEL,
  SORT_LABEL,
  groupCounts,
  type Motion,
  type SortKey,
  type VesselFilter,
} from "./filters";
import { flagOfMmsi } from "./mid";
import {
  GROUP_COLOR,
  displayName,
  groupOf,
  heardAgo,
  inDistress,
  isBeaconTest,
  vesselOpacity,
  type Vessel,
  type VesselGroup,
} from "./model";
import { speedText, type SpeedUnit } from "./units";

interface Props {
  /** Every vessel known (the type select counts these). */
  all: readonly Vessel[];
  /** The vessels that pass the filter, in the order to show. */
  shown: readonly Vessel[];
  filter: VesselFilter;
  onFilter: (f: VesselFilter) => void;
  sort: SortKey;
  onSort: (s: SortKey) => void;
  selected: number | null;
  onSelect: (mmsi: number | null) => void;
  nowMs: number;
  unit: SpeedUnit;
  receiver: Point | null;
}

export function VesselList({
  all,
  shown,
  filter,
  onFilter,
  sort,
  onSort,
  selected,
  onSelect,
  nowMs,
  unit,
  receiver,
}: Props) {
  const counts = groupCounts(all);
  const groups = GROUP_ORDER.filter((g) => (counts.get(g) ?? 0) > 0 || filter.group === g);
  return (
    <>
      <div className="flex flex-col gap-1.5 border-b border-border px-3 py-1.5">
        <label className="relative flex items-center">
          <span className="sr-only">Search vessels</span>
          <SearchIcon size={14} className="pointer-events-none absolute left-2.5 text-fg-subtle" />
          <input
            type="search"
            value={filter.query}
            onChange={(e) => onFilter({ ...filter, query: e.target.value })}
            placeholder="Name, MMSI, callsign, destination"
            className="focus-ring h-8 w-full rounded-md border border-border bg-surface-0 pr-2 pl-8 text-sm placeholder:text-fg-subtle max-phone:h-11 max-phone:text-base"
          />
        </label>
        <div className="grid grid-cols-2 gap-1.5">
          <Select
            size="sm"
            aria-label="Vessel type"
            value={filter.group}
            onChange={(group) => onFilter({ ...filter, group: group as VesselGroup | "all" })}
            options={[
              { value: "all", label: `All types (${all.length})` },
              ...groups.map((g) => ({
                value: g,
                label: `${GROUP_SHORT[g]} (${counts.get(g) ?? 0})`,
              })),
            ]}
          />
          <Select
            size="sm"
            aria-label="Movement"
            value={filter.motion}
            onChange={(motion) => onFilter({ ...filter, motion: motion as Motion })}
            options={(Object.keys(MOTION_LABEL) as Motion[]).map((m) => ({
              value: m,
              label: MOTION_LABEL[m],
            }))}
          />
        </div>
        <div className="flex items-center justify-between gap-2 text-xs text-fg-muted">
          <span data-testid="ais-count">
            {shown.length === all.length
              ? `${all.length} vessel${all.length === 1 ? "" : "s"}`
              : `${shown.length} of ${all.length} vessels`}
          </span>
          <Select
            size="sm"
            aria-label="Sort vessels"
            value={sort}
            onChange={(s) => onSort(s as SortKey)}
            options={(Object.keys(SORT_LABEL) as SortKey[]).map((s) => ({
              value: s,
              label: `Sort: ${SORT_LABEL[s]}`,
            }))}
          />
        </div>
      </div>
      <ul className="min-h-0 flex-1 overflow-y-auto" aria-label="Vessels">
        {shown.map((v) => (
          <VesselRow
            key={v.mmsi}
            v={v}
            selected={v.mmsi === selected}
            onSelect={onSelect}
            nowMs={nowMs}
            unit={unit}
            receiver={receiver}
          />
        ))}
        {shown.length === 0 && all.length > 0 && (
          <li className="px-3 py-4 text-sm text-fg-muted">No vessel matches the filter.</li>
        )}
      </ul>
    </>
  );
}

function VesselRow({
  v,
  selected,
  onSelect,
  nowMs,
  unit,
  receiver,
}: {
  v: Vessel;
  selected: boolean;
  onSelect: (mmsi: number | null) => void;
  nowMs: number;
  unit: SpeedUnit;
  receiver: Point | null;
}) {
  const group = groupOf(v);
  const flag = flagOfMmsi(v.mmsi);
  const speed = speedText(v.sogKn, unit);
  const distance =
    v.lat === null || v.lon === null ? null : fromReceiver(receiver, { lat: v.lat, lon: v.lon });
  const meta = [distance, v.typeText ?? GROUP_SHORT[group], v.destination, heardAgo(v, nowMs)]
    .filter((x): x is string => x !== null && x !== "")
    .join(" · ");
  return (
    <li>
      <PlainButton
        aria-pressed={selected}
        data-testid={`ais-row-${v.mmsi}`}
        onClick={() => onSelect(selected ? null : v.mmsi)}
        className={cn(
          "focus-ring flex w-full flex-col gap-0.5 border-b border-border/60 px-3 py-1.5 text-left text-sm hover:bg-surface-2 max-phone:min-h-11",
          selected && "bg-accent-soft",
        )}
        style={{ opacity: vesselOpacity(v, nowMs) }}
      >
        <span className="flex w-full items-baseline gap-2">
          <span
            aria-hidden="true"
            className="size-2 shrink-0 self-center rounded-full"
            style={{ background: GROUP_COLOR[group] }}
          />
          {flag !== null && flag.emoji !== "" && (
            <span aria-hidden="true" title={flag.country} className="shrink-0">
              {flag.emoji}
            </span>
          )}
          <span className="min-w-0 truncate font-medium text-fg">{displayName(v)}</span>
          {inDistress(v) && <Badge tone="danger">Distress</Badge>}
          {isBeaconTest(v) && <Badge tone="warn">Test</Badge>}
          <span className="num ml-auto shrink-0 text-xs text-fg-subtle" title={speed?.other}>
            {speed?.text ?? ""}
          </span>
        </span>
        <span className="truncate pl-4 text-xs text-fg-muted">{meta}</span>
      </PlainButton>
    </li>
  );
}
