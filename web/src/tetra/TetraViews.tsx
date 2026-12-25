// What the TETRA decoder knows beyond the calls on the air: the serving cell, its neighbours, the
// use of the carrier's timeslots and channel allocations, and the groups and subscribers heard.
// Everything comes from the polled status document; unknown stays a dash.

import { useEffect, useState, type ReactNode } from "react";
import { formatMhz } from "../decoders/events";
import { Badge, Button, PlainButton, SegmentedControl, cn } from "../ui";
import {
  ago,
  cellEncryptionLabel,
  formatDuration,
  loadLabel,
  networkLabel,
  type TetraNeighbour,
  type TetraSsi,
  type TetraStatus,
} from "./model";

export type TetraView = "log" | "cell" | "neighbours" | "channels" | "ssis";

/** Tuning to a neighbour's carrier. */
export interface TetraTuning {
  /** Where the selected receiver is now. */
  freqHz: number;
  /** Null when tuning there is possible, else why not. */
  blocked: (freqHz: number) => string | null;
  onTune: (freqHz: number) => void;
}

export function TetraViewTabs({
  status,
  value,
  onChange,
}: {
  status: TetraStatus;
  value: TetraView;
  onChange: (view: TetraView) => void;
}) {
  const count = (label: string, n: number) => (n > 0 ? `${label} ${n}` : label);
  return (
    <div className="shrink-0 overflow-x-auto border-b border-border px-3 py-1.5">
      <SegmentedControl<TetraView>
        size="sm"
        aria-label="TETRA view"
        value={value}
        onChange={onChange}
        className="whitespace-nowrap"
        options={[
          { value: "log", label: "Log" },
          { value: "cell", label: "Cell" },
          { value: "neighbours", label: count("Neighbours", status.neighbours.length) },
          { value: "channels", label: "Channels" },
          { value: "ssis", label: count("SSIs", status.ssis.length) },
        ]}
      />
    </div>
  );
}

/** The clock, once a second, for the ages in the tables. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);
  return now;
}

export function TetraDetails({
  view,
  status,
  stale,
  tuning,
}: {
  view: Exclude<TetraView, "log">;
  status: TetraStatus;
  stale: boolean;
  tuning: TetraTuning | null;
}) {
  const now = useNow();
  return (
    <div data-testid={`tetra-view-${view}`}>
      {stale && (
        <p role="status" className="px-3 pt-2 text-xs text-warn">
          Status unavailable: this is the last picture received.
        </p>
      )}
      {view === "cell" && <CellView status={status} now={now} />}
      {view === "neighbours" && <NeighbourView status={status} now={now} tuning={tuning} />}
      {view === "channels" && <ChannelView status={status} now={now} />}
      {view === "ssis" && <SsiView status={status} now={now} />}
    </div>
  );
}

const Empty = ({ children }: { children: ReactNode }) => (
  <p className="max-w-prose px-3 py-4 text-sm text-fg-muted">{children}</p>
);

function Facts({ items }: { items: [string, ReactNode][] }) {
  return (
    <dl className="grid grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-x-4 gap-y-2 px-3 py-2">
      {items.map(([label, value]) => (
        <div key={label} className="min-w-0">
          <dt className="text-[11px] tracking-wide text-fg-subtle uppercase">{label}</dt>
          <dd className="num text-sm break-words text-fg">{value ?? "—"}</dd>
        </div>
      ))}
    </dl>
  );
}

const mhz = (hz: number | null) => (hz === null ? null : `${formatMhz(hz)} MHz`);

function CellView({ status, now }: { status: TetraStatus; now: number }) {
  const { cell, signal, presence } = status;
  const since =
    signal.syncSinceMs === null || !status.sync
      ? null
      : formatDuration(Math.max(0, now - signal.syncSinceMs));
  const offset =
    status.offsetHz === null || !status.sync
      ? null
      : `${status.offsetHz >= 0 ? "+" : ""}${status.offsetHz} Hz`;
  const items: [string, ReactNode][] = [];
  if (cell !== null) {
    const encryption = cellEncryptionLabel(cell);
    items.push(
      ["MCC / MNC", networkLabel(cell)],
      ["Location area", cell.la],
      ["Colour code", cell.cc],
      ["Downlink", mhz(cell.dlHz)],
      ["Uplink", mhz(cell.ulHz)],
      ["Cell load", loadLabel(cell.load)],
      [
        "Encryption",
        encryption ?? (cell.encryption === "none" ? "no air interface encryption" : null),
      ],
      ["Encryption modes seen", cell.encryptionModes.join(", ") || null],
      ["CCK identifier", cell.cckId],
    );
  }
  if (status.dmoSync) {
    items.push(
      ["DM channel", signal.channel],
      ["Timeslot · frame", signal.slot === null ? null : `${signal.slot} · ${signal.frame ?? "—"}`],
      ["Level", signal.levelDbfs === null ? null : `${signal.levelDbfs} dBFS`],
    );
  }
  if (presence !== null && presence.mcc !== null && presence.mnc !== null) {
    items.push(["Repeater / gateway network", `${presence.mcc}/${presence.mnc}`]);
  }
  items.push(
    ["Carrier offset", offset],
    ["In sync for", since],
    ["Calls", status.calls],
    ["Messages", status.messages],
  );
  if (!status.dmoSync) {
    items.splice(items.length - 3, 0, [
      "Burst rate",
      signal.burstRate === null || !status.sync ? null : `${signal.burstRate} /s`,
    ]);
  }
  return (
    <div data-testid="tetra-cell-card">
      {cell === null && !status.dmoSync && (
        <p className="px-3 pt-2 text-sm text-fg-muted">No cell heard yet.</p>
      )}
      <Facts items={items} />
      {cell !== null && cell.services.length > 0 && (
        <Section title="Services">
          <div className="flex flex-wrap gap-1">
            {cell.services.map((s) => (
              <Badge key={s}>{s.replaceAll("-", " ")}</Badge>
            ))}
          </div>
        </Section>
      )}
      {status.pdus.length > 0 && (
        <Section title="Signalling seen">
          <ul className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
            {status.pdus.map((p) => (
              <li key={p.name} title={`last ${ago(p.lastSeenMs, now)}`}>
                <span className="font-mono text-fg-muted">{p.name}</span>{" "}
                <span className="num text-fg-subtle">×{p.count}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="px-3 pt-2 pb-3">
      <h3 className="mb-1 text-[11px] font-medium tracking-wide text-fg-subtle uppercase">
        {title}
      </h3>
      {children}
    </section>
  );
}

interface Column<T> {
  key: string;
  label: string;
  /** Sort value; unknown (null) goes last either way. Absent: not sortable. */
  sort?: (row: T) => number | null;
  render: (row: T) => ReactNode;
  className?: string;
}

interface Sort {
  key: string;
  ascending: boolean;
}

export function sortRows<T>(
  rows: readonly T[],
  value: (row: T) => number | null,
  ascending: boolean,
): T[] {
  return [...rows].sort((a, b) => {
    const x = value(a);
    const y = value(b);
    if (x === null || y === null) return x === y ? 0 : x === null ? 1 : -1;
    return ascending ? x - y : y - x;
  });
}

function SortTable<T>({
  label,
  columns,
  rows,
  rowKey,
  initial,
}: {
  label: string;
  columns: Column<T>[];
  rows: T[];
  rowKey: (row: T) => string | number;
  initial: Sort;
}) {
  const [sort, setSort] = useState(initial);
  const by = columns.find((c) => c.key === sort.key)?.sort;
  const sorted = by === undefined ? rows : sortRows(rows, by, sort.ascending);
  return (
    <table aria-label={label} className="w-full text-left text-sm">
      <thead className="text-[11px] text-fg-subtle uppercase">
        <tr className="border-b border-border">
          {columns.map((c) => (
            <th
              key={c.key}
              scope="col"
              className={cn("px-2 py-1 font-medium first:pl-3 last:pr-3", c.className)}
              aria-sort={
                sort.key === c.key ? (sort.ascending ? "ascending" : "descending") : undefined
              }
            >
              {c.sort === undefined ? (
                <span className={cn(c.label === "" && "sr-only")}>{c.label || "Action"}</span>
              ) : (
                <PlainButton
                  className="focus-ring rounded uppercase hover:text-fg"
                  onClick={() =>
                    setSort({ key: c.key, ascending: sort.key === c.key ? !sort.ascending : true })
                  }
                >
                  {c.label}
                  {sort.key === c.key && (sort.ascending ? " ↑" : " ↓")}
                </PlainButton>
              )}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {sorted.map((row) => (
          <tr key={rowKey(row)} className="border-b border-border/60">
            {columns.map((c) => (
              <td
                key={c.key}
                className={cn("num px-2 py-1.5 align-top first:pl-3 last:pr-3", c.className)}
              >
                {c.render(row)}
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

const PHONE_HIDDEN = "max-phone:hidden";

function NeighbourView({
  status,
  now,
  tuning,
}: {
  status: TetraStatus;
  now: number;
  tuning: TetraTuning | null;
}) {
  if (status.neighbours.length === 0) {
    return (
      <Empty>
        No neighbour cells yet. The cell announces them now and then in its network broadcast; some
        cells never do.
      </Empty>
    );
  }
  const columns: Column<TetraNeighbour>[] = [
    {
      key: "dl",
      label: "DL MHz",
      sort: (n) => n.dlHz,
      render: (n) => <span className="font-mono text-fg">{formatMhz(n.dlHz)}</span>,
    },
    { key: "la", label: "LA", sort: (n) => n.la, render: (n) => n.la ?? "—" },
    {
      key: "net",
      label: "MCC/MNC",
      className: PHONE_HIDDEN,
      render: (n) =>
        n.mcc === null || n.mnc === null ? "—" : networkLabel({ mcc: n.mcc, mnc: n.mnc }),
    },
    {
      key: "cell",
      label: "Cell",
      className: PHONE_HIDDEN,
      sort: (n) => n.cellId,
      render: (n) => n.cellId ?? "—",
    },
    {
      key: "load",
      label: "Load",
      sort: (n) => n.load,
      render: (n) => loadLabel(n.load) ?? "—",
    },
    {
      key: "sync",
      label: "Synced",
      className: PHONE_HIDDEN,
      render: (n) => (n.synced === null ? "—" : n.synced ? "yes" : "no"),
    },
    {
      key: "seen",
      label: "Seen",
      // Newest first when ascending: the age is what is shown.
      sort: (n) => (n.lastSeenMs === null ? null : -n.lastSeenMs),
      render: (n) => <span className="text-fg-muted">{ago(n.lastSeenMs, now)}</span>,
    },
    {
      key: "tune",
      label: "",
      className: "text-right",
      render: (n) => {
        if (tuning === null) return null;
        if (Math.abs(tuning.freqHz - n.dlHz) < 1) return <Badge tone="accent">tuned</Badge>;
        const reason = tuning.blocked(n.dlHz);
        return (
          <Button
            size="sm"
            variant="secondary"
            disabled={reason !== null}
            title={reason ?? `Tune the receiver to ${formatMhz(n.dlHz)} MHz`}
            aria-label={`Tune to ${formatMhz(n.dlHz)} MHz`}
            onClick={() => tuning.onTune(n.dlHz)}
          >
            <span>
              Tune<span className="max-phone:hidden"> here</span>
            </span>
          </Button>
        );
      },
    },
  ];
  // Said below the table too: a phone has no hover for the button's title.
  const blocked =
    tuning === null
      ? []
      : status.neighbours
          .map((n) => (Math.abs(tuning.freqHz - n.dlHz) < 1 ? null : tuning.blocked(n.dlHz)))
          .filter((r): r is string => r !== null);
  return (
    <>
      <SortTable
        label="Neighbour cells"
        columns={columns}
        rows={status.neighbours}
        rowKey={(n) => n.dlHz}
        initial={{ key: "dl", ascending: true }}
      />
      {[...new Set(blocked)].map((r) => (
        <p key={r} className="px-3 py-1.5 text-xs text-warn">
          {r}
        </p>
      ))}
    </>
  );
}

const SLOT_USE: Record<string, string> = {
  unallocated: "free",
  "assigned-control": "assigned control",
  "common-control": "common control",
  reserved: "reserved",
  traffic: "traffic",
};

function ChannelView({ status, now }: { status: TetraStatus; now: number }) {
  return (
    <>
      <Section title="Downlink timeslots of this carrier">
        <ol className="grid grid-cols-4 gap-1.5 pt-1">
          {[1, 2, 3, 4].map((tn) => {
            const slot = status.slots.find((s) => s.slot === tn);
            const call = status.now.find((c) => c.slots.includes(tn));
            const traffic = slot?.use === "traffic";
            return (
              <li
                key={tn}
                data-testid={`tetra-slot-${tn}`}
                className={cn(
                  "min-w-0 rounded-md border px-2 py-1 text-xs",
                  traffic ? "border-success/40 bg-success-soft" : "border-border bg-surface-2",
                )}
              >
                <div className="text-fg-subtle">TS {tn}</div>
                <div className={cn("truncate", traffic ? "text-success" : "text-fg")}>
                  {slot === undefined ? "—" : (SLOT_USE[slot.use] ?? slot.use)}
                </div>
                {traffic && call !== undefined && call.dst !== null && (
                  <div className="num truncate text-fg-muted">→ {call.dst}</div>
                )}
              </li>
            );
          })}
        </ol>
      </Section>
      {status.channels.length === 0 ? (
        <Empty>No channel allocations heard yet.</Empty>
      ) : (
        <SortTable
          label="Channel allocations"
          rows={status.channels}
          rowKey={(c) => `${c.dlHz}-${c.ssi ?? ""}-${c.slots.join("")}`}
          initial={{ key: "seen", ascending: true }}
          columns={[
            {
              key: "dl",
              label: "Carrier MHz",
              sort: (c) => c.dlHz,
              render: (c) => <span className="font-mono text-fg">{formatMhz(c.dlHz)}</span>,
            },
            { key: "ts", label: "TS", render: (c) => c.slots.join(", ") || "—" },
            { key: "ssi", label: "SSI", sort: (c) => c.ssi, render: (c) => c.ssi ?? "—" },
            {
              key: "usage",
              label: "Usage",
              className: PHONE_HIDDEN,
              sort: (c) => c.usage,
              render: (c) => c.usage ?? "—",
            },
            {
              key: "dir",
              label: "Direction",
              className: PHONE_HIDDEN,
              render: (c) => c.direction ?? "—",
            },
            {
              key: "count",
              label: "Times",
              className: PHONE_HIDDEN,
              sort: (c) => c.count,
              render: (c) => c.count,
            },
            {
              key: "seen",
              label: "Seen",
              sort: (c) => (c.lastSeenMs === null ? null : -c.lastSeenMs),
              render: (c) => <span className="text-fg-muted">{ago(c.lastSeenMs, now)}</span>,
            },
          ]}
        />
      )}
    </>
  );
}

const KIND: Record<TetraSsi["kind"], string> = {
  group: "group",
  subscriber: "radio",
  unknown: "",
};

function SsiView({ status, now }: { status: TetraStatus; now: number }) {
  if (status.ssis.length === 0) return <Empty>No group or radio heard yet.</Empty>;
  const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
  return (
    <SortTable
      label="Groups and subscribers"
      rows={status.ssis}
      rowKey={(s) => s.ssi}
      initial={{ key: "heard", ascending: true }}
      columns={[
        {
          key: "ssi",
          label: "SSI",
          sort: (s) => s.ssi,
          render: (s) => (
            <span className="flex flex-wrap items-center gap-x-1.5">
              <span className="font-mono text-fg">{s.ssi}</span>
              {KIND[s.kind] !== "" && (
                <span className="text-xs text-fg-subtle">{KIND[s.kind]}</span>
              )}
              {s.encrypted && <Badge tone="warn">encrypted</Badge>}
            </span>
          ),
        },
        {
          key: "activity",
          label: "Activity",
          sort: (s) => s.calls + s.messages,
          render: (s) =>
            [
              s.calls > 0 ? plural(s.calls, "call") : null,
              s.messages > 0 ? plural(s.messages, "msg") : null,
            ]
              .filter((part) => part !== null)
              .join(" · ") || "—",
        },
        {
          key: "partner",
          label: "Last partner",
          render: (s) => <span className="font-mono">{s.partner ?? "—"}</span>,
        },
        {
          key: "what",
          label: "Last heard as",
          className: PHONE_HIDDEN,
          render: (s) => <span className="text-xs text-fg-muted">{s.last ?? "—"}</span>,
        },
        {
          key: "heard",
          label: "Heard",
          sort: (s) => (s.lastHeardMs === null ? null : -s.lastHeardMs),
          render: (s) => <span className="text-fg-muted">{ago(s.lastHeardMs, now)}</span>,
        },
      ]}
    />
  );
}
