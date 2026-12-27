// The tabs below the monitor's timeline: calls, neighbour cells, groups and radios, everything
// about the cell, and messages. Unknown stays a dash.

import { useState, type ReactNode } from "react";
import { formatMhz, formatTime, type DecoderEvent } from "../decoders/events";
import { eventData } from "../decoders/render";
import { digitalMode, expectText } from "../digital/modes";
import { Badge, Button, PlainButton, cn } from "../ui";
import {
  TETRA_CALL_END,
  TETRA_SDS,
  TETRA_STATUS,
  ago,
  callFacts,
  cellEncryptionLabel,
  formatDuration,
  loadLabel,
  parseCall,
  parseRoute,
  routeLabel,
  type TetraCall,
  type TetraNeighbour,
  type TetraStatus,
  type TetraVoiceSelection,
} from "./model";
import {
  MAX_VOICE_LIST,
  SLOT_USE,
  groupColor,
  partyKind,
  protocolName,
  talkerOf,
  toggleListed,
} from "./monitor";
import { useServerNow } from "./useServerNow";

/** Tuning to a neighbour's carrier. */
export interface TetraTuning {
  /** Where the selected receiver is now. */
  freqHz: number;
  /** Null when tuning there is possible, else why not. */
  blocked: (freqHz: number) => string | null;
  onTune: (freqHz: number) => void;
}

interface TabProps {
  status: TetraStatus;
  stale: boolean;
  offsetMs: number;
  frozenMs: number | null;
}

const Empty = ({ children }: { children: ReactNode }) => (
  <p className="max-w-prose px-3 py-4 text-sm text-fg-muted">{children}</p>
);

/** Columns that a narrow monitor leaves out. */
const WIDE = "@max-lg/tetra:hidden";
const TABLE = "w-full text-left text-sm";
const HEAD = "text-[11px] text-fg-subtle uppercase";
const TH = "px-1.5 py-1 font-medium first:pl-3 last:pr-3";
const TD = "num px-1.5 py-1.5 align-top first:pl-3 last:pr-3";

/** A group or radio number with its colour. */
const SsiMark = ({ ssi }: { ssi: number }) => (
  <span className="whitespace-nowrap">
    <span
      aria-hidden="true"
      className="mr-1.5 inline-block size-2 rounded-full"
      style={{ background: groupColor(ssi) }}
    />
    <span className="font-mono text-fg">{ssi}</span>
  </span>
);

// ---------- calls ----------

const ENDED: Record<string, string> = {
  release: "released",
  lost: "signal lost",
  "new-call": "replaced",
  stop: "decoder stopped",
};

interface CallRow {
  key: string;
  call: TetraCall;
  tsMs: number | null;
  running: boolean;
}

/** Calls on the air, then the finished ones, newest first. */
export function callRows(
  status: TetraStatus,
  events: readonly DecoderEvent[],
  stale: boolean,
): CallRow[] {
  const live = stale ? [] : status.now;
  const running = [...live]
    .sort((a, b) => (b.startedMs ?? 0) - (a.startedMs ?? 0))
    .map((call) => ({ key: `now-${call.id}`, call, tsMs: call.startedMs, running: true }));
  const done: CallRow[] = [];
  for (const e of events) {
    if (e.kind !== TETRA_CALL_END) continue;
    const call = parseCall(eventData(e));
    if (call !== null) done.push({ key: `e-${e.id}`, call, tsMs: e.tsMs, running: false });
  }
  // Without the history (a guest, or before it loaded) the status still knows the last one.
  const last = status.last;
  if (done.length === 0 && !stale && last !== null && !live.some((c) => c.id === last.id)) {
    done.push({ key: `last-${last.id}`, call: last, tsMs: last.startedMs, running: false });
  }
  return [...running, ...done];
}

function CallState({ row: { call, running } }: { row: CallRow }) {
  return (
    <span className="flex flex-wrap items-center gap-1">
      {running && (
        <Badge tone="success" dot pulse className="motion-reduce:[&>span]:animate-none">
          running
        </Badge>
      )}
      {running && call.audio === "heard" && <Badge tone="accent">you hear it</Badge>}
      {call.encrypted && (
        <Badge tone="warn" title="The audio of encrypted calls is not played">
          encrypted{call.muted ? " · muted" : ""}
        </Badge>
      )}
      {!call.encrypted && call.muted && <Badge tone="warn">audio withheld</Badge>}
      {call.dmo !== null && <Badge>{routeLabel(call.dmo)}</Badge>}
      {!running && !call.muted && call.audioMs === 0 && (call.voiceMs ?? 0) > 0 && (
        <span
          className="text-xs text-fg-subtle"
          title="Voice was on the air but not decoded: no ETSI codec, or another call was being heard"
        >
          no audio
        </span>
      )}
      {!running && !call.encrypted && (
        <span className="text-xs text-fg-subtle">
          {call.reason === null ? "ended" : (ENDED[call.reason] ?? call.reason)}
        </span>
      )}
    </span>
  );
}

/** Everything known about a call, label and value, with the technical term where one helps. */
function details({ call, running }: CallRow): [string, string][] {
  const facts: [string, string | null][] = [
    ["Caller (SSI)", call.src === null ? null : String(call.src)],
    ["Last talker (SSI)", call.talker === null ? null : String(call.talker)],
    [
      call.callType === "individual" ? "Called radio (SSI)" : "Group (GSSI)",
      call.dst === null ? null : String(call.dst),
    ],
    ["Traffic channel (TCH, usage marker)", call.usage === null ? null : String(call.usage)],
    ["Call identifier", call.cid === null ? null : String(call.cid)],
    ["Encryption", call.encrypted ? "encrypted" : "clear"],
    ["Direct mode", call.dmo === null ? null : routeLabel(call.dmo)],
    ...callFacts(call),
  ];
  if (!running) {
    facts.push(
      ["Duration", call.durationMs === null ? null : formatDuration(call.durationMs)],
      ["Voice on air", call.voiceMs === null ? null : formatDuration(call.voiceMs)],
      ["Voice decoded", call.audioMs === null ? null : formatDuration(call.audioMs)],
      ["Ended", call.reason === null ? null : (ENDED[call.reason] ?? call.reason)],
      ["Network notice", call.detail],
    );
  }
  return facts.filter((f): f is [string, string] => f[1] !== null);
}

export function CallsTab({
  status,
  stale,
  offsetMs,
  frozenMs,
  events,
  running,
  toolProblem,
}: TabProps & { events: readonly DecoderEvent[]; running: boolean; toolProblem: boolean }) {
  const now = useServerNow(offsetMs, frozenMs, 1000);
  const [open, setOpen] = useState<string | null>(null);
  const rows = callRows(status, events, stale);
  if (rows.length === 0) {
    return (
      <div className="px-3 py-4 text-sm text-fg-muted" data-testid="tetra-empty">
        <p className="font-medium text-fg">
          {toolProblem && status.tool.state === "missing"
            ? "Waiting for tetra-rx"
            : running
              ? "Listening…"
              : "Waiting for the decoder"}
        </p>
        <p className="mt-1 max-w-prose">{expectText(digitalMode("tetra"), null)}</p>
      </div>
    );
  }
  return (
    <table aria-label="Calls" className={TABLE}>
      <thead className={HEAD}>
        <tr className="border-b border-border">
          <th className={TH}>When</th>
          <th className={cn(TH, WIDE)} title="Timeslot">
            Slot
          </th>
          <th className={TH}>To</th>
          <th className={TH}>Talker</th>
          <th className={cn(TH, WIDE)}>Duration</th>
          <th className={TH}>State</th>
          <th className={TH}>
            <span className="sr-only">Details</span>
          </th>
        </tr>
      </thead>
      {rows.map((row) => {
        const { call } = row;
        const talker = talkerOf(call);
        const duration = row.running
          ? call.startedMs === null
            ? null
            : Math.max(0, now - call.startedMs)
          : call.durationMs;
        const expanded = open === row.key;
        return (
          <tbody key={row.key} data-testid={row.running ? "tetra-now-call" : "tetra-call"}>
            <tr className={cn("border-b border-border/60", row.running && "bg-success-soft/40")}>
              <td className={cn(TD, "text-xs whitespace-nowrap text-fg-subtle")}>
                {row.running ? "now" : row.tsMs === null ? "—" : formatTime(row.tsMs)}
              </td>
              <td className={cn(TD, WIDE)}>{call.slots.join(", ") || "—"}</td>
              <td className={TD}>
                {call.dst === null ? (
                  "—"
                ) : (
                  <span title={`${partyKind(status, call.dst, call.callType)} ${call.dst}`}>
                    <SsiMark ssi={call.dst} />
                  </span>
                )}
              </td>
              <td className={cn(TD, "font-mono text-fg")} data-testid="tetra-talker">
                {talker ?? (call.dmo === null ? "?" : "unknown")}
              </td>
              <td className={cn(TD, WIDE, "whitespace-nowrap")}>
                {duration === null ? "—" : formatDuration(duration)}
              </td>
              <td className={TD}>
                <CallState row={row} />
              </td>
              <td className={cn(TD, "text-right")}>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-expanded={expanded}
                  aria-label={`Details of the call to ${call.dst ?? "an unknown party"}`}
                  onClick={() => setOpen(expanded ? null : row.key)}
                >
                  {expanded ? "Less" : "More"}
                </Button>
              </td>
            </tr>
            {expanded && (
              <tr className="border-b border-border/60">
                <td colSpan={7}>
                  <Facts items={details(row)} />
                </td>
              </tr>
            )}
          </tbody>
        );
      })}
    </table>
  );
}

// ---------- messages ----------

export function MessagesTab({ events }: { events: readonly DecoderEvent[] }) {
  const rows = events.filter((e) => e.kind === TETRA_SDS || e.kind === TETRA_STATUS);
  if (rows.length === 0) {
    return <Empty>No short messages or status messages heard yet.</Empty>;
  }
  const text = (v: unknown) => (typeof v === "string" && v !== "" ? v : null);
  const number = (v: unknown) => (typeof v === "number" ? v : null);
  return (
    <table aria-label="Messages" className={TABLE}>
      <thead className={HEAD}>
        <tr className="border-b border-border">
          <th className={TH}>When</th>
          <th className={TH}>From</th>
          <th className={TH}>To</th>
          <th className={TH}>Message</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((e) => {
          const d = eventData(e);
          const src = number(d.src);
          const dst = number(d.dst);
          const route = parseRoute(d);
          const protocol = text(d.protocol);
          const lat = number(d.lat);
          const lon = number(d.lon);
          const speed = number(d.speed_kmh);
          const position =
            lat === null || lon === null ? null : `${lat.toFixed(6)}, ${lon.toFixed(6)}`;
          const status = e.kind === TETRA_STATUS;
          const body = text(d.text) ?? position;
          const info = text(d.info);
          return (
            <tr key={e.id} className="border-b border-border/60">
              <td className={cn(TD, "text-xs whitespace-nowrap text-fg-subtle")}>
                {formatTime(e.tsMs)}
              </td>
              <td className={cn(TD, "font-mono")} title="Sending radio (SSI)">
                {src ?? "?"}
              </td>
              <td className={TD}>{dst === null ? "—" : <SsiMark ssi={dst} />}</td>
              <td className={cn(TD, "break-words whitespace-normal")}>
                <span
                  className="text-xs text-fg-subtle"
                  title={
                    status
                      ? "Pre-coded status (TETRA status value); what the number means is up to the network's operator"
                      : protocol === null
                        ? "Short data service (SDS)"
                        : `Short data service (SDS), protocol ${protocol}`
                  }
                >
                  {status ? `Status message ${number(d.status) ?? "?"}` : protocolName(protocol)}
                </span>
                {!status && <span className="block text-fg">{body ?? info ?? "—"}</span>}
                {!status && position !== null && text(d.text) !== null && (
                  <span className="block text-xs text-fg-muted">{position}</span>
                )}
                {!status && speed !== null && (
                  <span className="block text-xs text-fg-muted">{speed} km/h</span>
                )}
                {!status && info !== null && body !== null && (
                  <span className="block text-xs text-fg-subtle">{info}</span>
                )}
                {route !== null && <Badge>{routeLabel(route)}</Badge>}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

// ---------- cell ----------

type Fact = [label: string, value: ReactNode, explanation?: string];

function Facts({ items }: { items: Fact[] }) {
  return (
    <dl className="grid grid-cols-[repeat(auto-fill,minmax(10rem,1fr))] gap-x-4 gap-y-2 px-3 py-2">
      {items.map(([label, value, explanation]) => (
        <div key={label} className="min-w-0">
          <dt className="text-[11px] tracking-wide text-fg-subtle uppercase">{label}</dt>
          <dd className="num text-sm break-words text-fg">{value ?? "—"}</dd>
          {explanation !== undefined && (
            <dd className="text-xs break-words text-fg-muted">{explanation}</dd>
          )}
        </div>
      ))}
    </dl>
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

const mhz = (hz: number | null) => (hz === null ? null : `${formatMhz(hz)} MHz`);
const joined = (parts: (string | null)[]) => parts.filter((p) => p !== null).join("; ");

export function CellTab({ status, stale, offsetMs, frozenMs }: TabProps) {
  const now = useServerNow(offsetMs, frozenMs, 1000);
  const { cell, signal, presence, codec, tool } = status;
  const items: Fact[] = [];
  if (cell !== null) {
    items.push(
      ["Network (MCC / MNC)", `${cell.mcc}/${cell.mnc}`, "Country and network number"],
      ["Location area (LA)", cell.la, "The part of the network this cell belongs to"],
      ["Colour code (CC)", cell.cc, "Tells cells on the same frequency apart"],
      ["Downlink", mhz(cell.dlHz), "The cell transmits here"],
      ["Uplink", mhz(cell.ulHz), "Radios answer here; not received"],
      ["Cell load", loadLabel(cell.load), "As the cell announces it"],
      [
        "Encryption",
        cellEncryptionLabel(cell) ??
          (cell.encryption === "none" ? "no air interface encryption" : null),
        "Encrypted calls are flagged, never decrypted",
      ],
      ["Encryption modes seen", cell.encryptionModes.join(", ") || null],
      ["Cipher key (CCK identifier)", cell.cckId, "Which common key the cell announces"],
    );
  }
  if (status.dmoSync) {
    items.push(
      ["DM channel", signal.channel, "Direct mode channel A or B"],
      ["Timeslot · frame", signal.slot === null ? null : `${signal.slot} · ${signal.frame ?? "—"}`],
      ["Level", signal.levelDbfs === null ? null : `${signal.levelDbfs} dBFS`],
    );
  }
  if (presence !== null && presence.mcc !== null && presence.mnc !== null) {
    items.push(["Repeater / gateway network", `${presence.mcc}/${presence.mnc}`]);
  }
  if (!status.dmoSync) {
    items.push([
      "Burst rate",
      signal.burstRate === null || !status.sync ? null : `${signal.burstRate} /s`,
      "About 71 per second is complete reception",
    ]);
  }
  items.push(
    [
      "Carrier offset",
      status.offsetHz === null || !status.sync
        ? null
        : `${status.offsetHz >= 0 ? "+" : ""}${status.offsetHz} Hz`,
      "How far the signal is off the tuned frequency",
    ],
    [
      "In sync for",
      signal.syncSinceMs === null || !status.sync
        ? null
        : formatDuration(Math.max(0, now - signal.syncSinceMs)),
    ],
    ["Calls", status.calls, "Since the decoder started"],
    ["Messages", status.messages, "Since the decoder started"],
    [
      "Speech codec (ETSI)",
      codec.state,
      joined([codec.detail ?? codec.message, codec.dir, ...codec.searched]) || undefined,
    ],
    ["Trunked decoder (tetra-rx)", tool.state, joined([tool.message, tool.path]) || undefined],
  );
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
      {!stale && status.slots.length > 0 && (
        <Section title="Timeslot use on this carrier">
          <ul className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
            {status.slots.map((s) => (
              <li key={s.slot} title={`last read ${ago(s.lastSeenMs, now)}`}>
                <span className="font-mono text-fg-muted">TS{s.slot}</span>{" "}
                <span className="text-fg">{SLOT_USE[s.use] ?? s.use}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
      <Channels status={status} now={now} />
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

const DIRECTION: Record<string, string> = {
  downlink: "cell to radio",
  uplink: "radio to cell",
  both: "both ways",
};

function Channels({ status, now }: { status: TetraStatus; now: number }) {
  return (
    <Section title="Channel allocations">
      {status.channels.length === 0 ? (
        <p className="text-xs text-fg-muted">No channel allocations heard yet.</p>
      ) : (
        <table aria-label="Channel allocations" className={TABLE}>
          <thead className={HEAD}>
            <tr className="border-b border-border">
              <th className={TH}>Carrier MHz</th>
              <th className={TH} title="Timeslots">
                Slots
              </th>
              <th className={TH} title="Group or radio (SSI)">
                Number
              </th>
              <th className={cn(TH, WIDE)} title="Usage marker">
                Channel
              </th>
              <th className={cn(TH, WIDE)}>Direction</th>
              <th className={cn(TH, WIDE)}>Times</th>
              <th className={TH}>Seen</th>
            </tr>
          </thead>
          <tbody>
            {status.channels.map((c) => (
              <tr key={`${c.dlHz}-${c.ssi ?? ""}-${c.slots.join("")}`}>
                <td className={cn(TD, "font-mono")}>{formatMhz(c.dlHz)}</td>
                <td className={TD}>{c.slots.join(", ") || "—"}</td>
                <td className={TD}>{c.ssi ?? "—"}</td>
                <td className={cn(TD, WIDE)}>{c.usage ?? "—"}</td>
                <td className={cn(TD, WIDE)}>
                  {c.direction === null ? "—" : (DIRECTION[c.direction] ?? c.direction)}
                </td>
                <td className={cn(TD, WIDE)}>{c.count}</td>
                <td className={cn(TD, "text-fg-muted")}>{ago(c.lastSeenMs, now)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Section>
  );
}

// ---------- sortable tables ----------

interface Column<T> {
  key: string;
  label: string;
  title?: string;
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
    <table aria-label={label} className={TABLE}>
      <thead className={HEAD}>
        <tr className="border-b border-border">
          {columns.map((c) => (
            <th
              key={c.key}
              scope="col"
              title={c.title}
              className={cn(TH, c.className)}
              aria-sort={
                sort.key === c.key ? (sort.ascending ? "ascending" : "descending") : undefined
              }
            >
              {c.sort === undefined ? (
                c.label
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
              <td key={c.key} className={cn(TD, c.className)}>
                {c.render(row)}
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

// ---------- neighbour cells ----------

export function NeighboursTab({
  status,
  offsetMs,
  frozenMs,
  tuning,
  noRights,
}: TabProps & {
  tuning: TetraTuning | null;
  /** Why the viewer may not tune at all. */
  noRights: string | null;
}) {
  const now = useServerNow(offsetMs, frozenMs, 1000);
  if (status.neighbours.length === 0) {
    return (
      <Empty>
        No neighbour cells yet. The cell announces them now and then in its network broadcast; some
        cells never do.
      </Empty>
    );
  }
  const tuned = (hz: number) => tuning !== null && Math.abs(tuning.freqHz - hz) < 1;
  const reason = (hz: number): string | null =>
    noRights ?? (tuning === null ? "No receiver to tune here" : tuning.blocked(hz));
  const columns: Column<TetraNeighbour>[] = [
    {
      key: "dl",
      label: "DL MHz",
      title: "Downlink frequency",
      sort: (n) => n.dlHz,
      render: (n) => <span className="font-mono text-fg">{formatMhz(n.dlHz)}</span>,
    },
    {
      key: "la",
      label: "Area",
      title: "Location area (LA)",
      sort: (n) => n.la,
      render: (n) => n.la ?? "—",
    },
    {
      key: "net",
      label: "Network",
      title: "MCC/MNC",
      className: WIDE,
      render: (n) => (n.mcc === null || n.mnc === null ? "—" : `${n.mcc}/${n.mnc}`),
    },
    {
      key: "cell",
      label: "Cell",
      title: "Cell identifier",
      className: WIDE,
      sort: (n) => n.cellId,
      render: (n) => n.cellId ?? "—",
    },
    { key: "load", label: "Load", sort: (n) => n.load, render: (n) => loadLabel(n.load) ?? "—" },
    {
      key: "sync",
      label: "Synced",
      title: "Whether it is in step with this cell",
      className: WIDE,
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
        if (tuned(n.dlHz)) return <Badge tone="accent">tuned</Badge>;
        const why = reason(n.dlHz);
        return (
          <Button
            size="sm"
            variant="secondary"
            disabled={why !== null}
            title={why ?? `Tune the receiver to ${formatMhz(n.dlHz)} MHz`}
            aria-label={`Tune to ${formatMhz(n.dlHz)} MHz`}
            onClick={() => tuning?.onTune(n.dlHz)}
          >
            Tune
          </Button>
        );
      },
    },
  ];
  // Said below the table too: a phone has no hover for the button's title.
  const why = status.neighbours
    .map((n) => (tuned(n.dlHz) ? null : reason(n.dlHz)))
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
      {[...new Set(why)].map((r) => (
        <p key={r} className="px-3 py-1.5 text-xs text-warn">
          {r}
        </p>
      ))}
    </>
  );
}

// ---------- groups and radios ----------

interface Party {
  ssi: number;
  kind: "group" | "subscriber" | "unknown";
  calls: number;
  messages: number;
  partner: number | null;
  last: string | null;
  encrypted: boolean;
  lastHeardMs: number | null;
}

const KIND: Record<Party["kind"], string> = { group: "group", subscriber: "radio", unknown: "" };

/** Everybody heard, plus listed numbers that were not heard lately, so they can be taken off. */
function parties(status: TetraStatus, selection: TetraVoiceSelection | null): Party[] {
  const listed = selection === null ? [] : [...selection.preferred, ...selection.blocked];
  const missing = listed.filter((n) => !status.ssis.some((s) => s.ssi === n));
  return [
    ...status.ssis,
    ...missing.map((ssi) => ({
      ssi,
      kind: "unknown" as const,
      calls: 0,
      messages: 0,
      partner: null,
      last: null,
      encrypted: false,
      lastHeardMs: null,
    })),
  ];
}

export function GroupsTab({
  status,
  offsetMs,
  frozenMs,
  selection,
  blocked,
  onChange,
}: TabProps & {
  selection: TetraVoiceSelection | null;
  blocked: string | null;
  onChange: (next: (base: TetraVoiceSelection) => TetraVoiceSelection) => void;
}) {
  const now = useServerNow(offsetMs, frozenMs, 1000);
  const rows = parties(status, selection);
  if (rows.length === 0) return <Empty>No group or radio heard yet.</Empty>;
  const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
  const listButton = (s: Party, list: "preferred" | "blocked") => {
    // The plugin refuses 0 in a list.
    if (s.ssi === 0) return null;
    const on = selection?.[list].includes(s.ssi) ?? false;
    const full = !on && (selection?.[list].length ?? 0) >= MAX_VOICE_LIST;
    const verb = list === "preferred" ? "Prefer" : "Block";
    return (
      <Button
        size="sm"
        variant={on ? (list === "blocked" ? "danger" : "primary") : "secondary"}
        aria-pressed={on}
        aria-label={`${verb} ${s.ssi}`}
        disabled={blocked !== null || full}
        title={
          blocked ??
          (full
            ? `The list is full (${MAX_VOICE_LIST})`
            : list === "preferred"
              ? "Heard first when several calls wait"
              : "Never heard")
        }
        onClick={() => onChange((base) => toggleListed(base, list, s.ssi))}
      >
        {list === "preferred" ? (on ? "Preferred" : "Prefer") : on ? "Blocked" : "Block"}
      </Button>
    );
  };
  const columns: Column<Party>[] = [
    {
      key: "ssi",
      label: "Number",
      title: "Group (GSSI) or radio (SSI)",
      sort: (s) => s.ssi,
      render: (s) => (
        <span className="flex flex-wrap items-center gap-x-1.5">
          <SsiMark ssi={s.ssi} />
          {KIND[s.kind] !== "" && <span className="text-xs text-fg-subtle">{KIND[s.kind]}</span>}
          {s.encrypted && <Badge tone="warn">encrypted</Badge>}
        </span>
      ),
    },
    {
      key: "activity",
      label: "Activity",
      className: WIDE,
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
      className: WIDE,
      render: (s) => <span className="font-mono">{s.partner ?? "—"}</span>,
    },
    {
      key: "what",
      label: "Last heard as",
      title: "Name of the last signalling message or kind of event",
      className: "@max-2xl/tetra:hidden",
      render: (s) => <span className="text-xs text-fg-muted">{s.last ?? "—"}</span>,
    },
    {
      key: "heard",
      label: "Seen",
      sort: (s) => (s.lastHeardMs === null ? null : -s.lastHeardMs),
      render: (s) => <span className="text-fg-muted">{ago(s.lastHeardMs, now)}</span>,
    },
    {
      key: "lists",
      label: "Hear",
      className: "text-right",
      render: (s) => (
        <span className="inline-flex flex-wrap justify-end gap-1">
          {listButton(s, "preferred")}
          {listButton(s, "blocked")}
        </span>
      ),
    },
  ];
  return (
    <>
      {blocked !== null && <p className="px-3 pt-1.5 text-xs text-fg-muted">{blocked}</p>}
      <SortTable
        label="Groups and radios"
        rows={rows}
        rowKey={(s) => s.ssi}
        initial={{ key: "heard", ascending: true }}
        columns={columns}
      />
    </>
  );
}
