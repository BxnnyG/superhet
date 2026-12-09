import { useCallback, useMemo, useState } from "react";
import { SHELL_QUERY, useMediaQuery } from "../shell/useMediaQuery";
import { formatDateTime, formatMhz } from "../format";
import {
  Badge,
  Button,
  ChevronDownIcon,
  ChevronRightIcon,
  DownloadIcon,
  EmptyState,
  PlainButton,
  RefreshIcon,
  Select,
  TextField,
  cn,
} from "../ui";
import { BUTTON_SIZE, BUTTON_VARIANT } from "../ui/Button";
import { RANGE_OPTIONS } from "./auditFilter";
import { formatBytes } from "./AuditSettingsSection";
import { Card, LoadState, SectionHeader, copyText } from "./common";
import type {
  CsvFlavour,
  HistoryApi,
  HistoryEvent,
  HistoryOverview,
  HistoryStats,
} from "./historyApi";
import {
  EMPTY_HISTORY_FORM,
  activeHistoryFilters,
  historyProblem,
  shortSource,
  toHistoryFilter,
  type HistoryForm,
} from "./historyFilter";
import { useLoad } from "./useLoad";

const PAGE_SIZES = [
  { value: "50", label: "50 rows" },
  { value: "100", label: "100 rows" },
  { value: "250", label: "250 rows" },
  { value: "500", label: "500 rows" },
];

const CSV_FLAVOURS: { value: CsvFlavour; label: string }[] = [
  { value: "standard", label: "CSV (comma, UTF-8)" },
  { value: "excel", label: "CSV for Excel (UTF-8 with BOM, comma)" },
  { value: "excel-de", label: "CSV for Excel, German (UTF-8 with BOM, semicolon)" },
];

const DAY_ROWS_SHOWN = 14;

const GROUP = (n: number) => n.toLocaleString("en-US");

/**
 * Everything the decoders received and stored, for admins: filter by time, plugin, device, VFO,
 * frequency, message text and address / callsign / ICAO / MMSI, page through it, see totals per
 * plugin and day, and export exactly what the filter shows (CSV or JSON Lines, streamed by the
 * server). Reads the same table as the per-user history; retention is set by the worker.
 */
export function DecoderHistorySection({ api }: { api: HistoryApi }) {
  const [form, setForm] = useState<HistoryForm>(EMPTY_HISTORY_FORM);
  // The filter the table shows; changed by Apply / Reset / Refresh so typing does not query.
  const [applied, setApplied] = useState(() => toHistoryFilter(EMPTY_HISTORY_FORM));
  const [pageSize, setPageSize] = useState("100");
  // Cursor stack: the first page has no cursor, every further page the cursor of the last row.
  const [cursors, setCursors] = useState<(string | undefined)[]>([undefined]);
  const [expanded, setExpanded] = useState<number | null>(null);
  const [flavour, setFlavour] = useState<CsvFlavour>("standard");
  const wide = useMediaQuery(SHELL_QUERY);
  const [fieldsOpen, setFieldsOpen] = useState<boolean | null>(null);
  const showFields = fieldsOpen ?? wide;
  const problem = historyProblem(form);
  const cursor = cursors[cursors.length - 1];

  const loadOverview = useCallback((s: AbortSignal) => api.overview(s), [api]);
  const overview = useLoad(loadOverview);
  const loadPage = useCallback(
    (s: AbortSignal) => api.page(applied, { limit: Number(pageSize), cursor }, s),
    [api, applied, pageSize, cursor],
  );
  const page = useLoad(loadPage);
  const loadStats = useCallback((s: AbortSignal) => api.stats(applied, s), [api, applied]);
  const stats = useLoad(loadStats);

  const set = (patch: Partial<HistoryForm>) => setForm((f) => ({ ...f, ...patch }));
  const apply = () => {
    if (problem !== null) return;
    // A relative range is resolved now, so Refresh also moves "last 24 hours" forward.
    setApplied(toHistoryFilter(form));
    setCursors([undefined]);
    setExpanded(null);
    overview.reload();
  };
  const reset = () => {
    setForm(EMPTY_HISTORY_FORM);
    setApplied(toHistoryFilter(EMPTY_HISTORY_FORM));
    setCursors([undefined]);
    setExpanded(null);
  };
  const n = activeHistoryFilters(form);

  const csv = useMemo(() => api.exportUrl(applied, "csv", flavour), [api, applied, flavour]);
  const jsonl = useMemo(() => api.exportUrl(applied, "jsonl"), [api, applied]);
  const events = page.data?.events ?? [];
  const next = page.data?.nextCursor ?? null;
  const ov = overview.data;

  const options = (
    rows: { name: string; count: number }[] | undefined,
    label = (s: string) => s,
  ) => [
    { value: "", label: "Any" },
    ...(rows ?? []).map((r) => ({ value: r.name, label: `${label(r.name)} (${GROUP(r.count)})` })),
  ];

  return (
    <div>
      <SectionHeader
        title="Decoder history"
        description="Everything the decoders received and stored: pager messages, APRS, sensors, aircraft, ships, FT8 and more. Filter it, page through it and export what you see."
      />

      <OverviewCard overview={ov} error={overview.error} />

      <Card className="mb-4">
        <form
          className="flex flex-col gap-4 p-4"
          aria-label="History filters"
          onSubmit={(e) => {
            e.preventDefault();
            apply();
          }}
        >
          <div className={showFields ? "grid gap-3 sm:grid-cols-2 lg:grid-cols-4" : "hidden"}>
            <Select
              label="Time range"
              value={form.range}
              onChange={(v) => set({ range: v as HistoryForm["range"] })}
              options={RANGE_OPTIONS}
            />
            {form.range === "custom" && (
              <>
                <TextField
                  label="From"
                  type="datetime-local"
                  value={form.from}
                  onChange={(e) => set({ from: e.target.value })}
                />
                <TextField
                  label="To"
                  type="datetime-local"
                  value={form.to}
                  onChange={(e) => set({ to: e.target.value })}
                />
              </>
            )}
            <Select
              label="Plugin"
              value={form.source}
              onChange={(v) => set({ source: v })}
              options={options(
                ov?.sources.map((s) => ({ name: s.name, count: s.count })),
                shortSource,
              )}
            />
            <Select
              label="Event type"
              value={form.kind}
              onChange={(v) => set({ kind: v })}
              options={options(ov?.kinds)}
            />
            <Select
              label="Device"
              value={form.device}
              onChange={(v) => set({ device: v })}
              options={options(ov?.devices)}
            />
            <TextField
              label="VFO"
              inputMode="numeric"
              placeholder="any"
              value={form.vfo}
              onChange={(e) => set({ vfo: e.target.value })}
            />
            <TextField
              label="Frequency from (MHz)"
              inputMode="decimal"
              placeholder="e.g. 439.9"
              value={form.freqMin}
              onChange={(e) => set({ freqMin: e.target.value })}
            />
            <TextField
              label="Frequency to (MHz)"
              inputMode="decimal"
              placeholder="e.g. 440.1"
              value={form.freqMax}
              onChange={(e) => set({ freqMax: e.target.value })}
            />
            <TextField
              label="Message contains"
              placeholder="free text"
              value={form.text}
              onChange={(e) => set({ text: e.target.value })}
            />
            <TextField
              label="Address / callsign / ICAO / MMSI"
              placeholder="1234, DL1ABC, 3C6444, 211234560"
              spellCheck={false}
              autoCapitalize="off"
              value={form.identifier}
              onChange={(e) => set({ identifier: e.target.value })}
              error={problem}
            />
            <Select
              label="Order"
              value={form.order}
              onChange={(v) => set({ order: v as HistoryForm["order"] })}
              options={[
                { value: "newest", label: "Newest first" },
                { value: "oldest", label: "Oldest first" },
              ]}
            />
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              aria-expanded={showFields}
              icon={<ChevronDownIcon size={14} className={showFields ? "" : "-rotate-90"} />}
              onClick={() => setFieldsOpen(!showFields)}
              className="shell:hidden"
            >
              Filters{n > 0 ? ` (${n})` : ""}
            </Button>
            <Button type="submit" variant="primary" disabled={problem !== null}>
              Apply filters{n > 0 ? ` (${n})` : ""}
            </Button>
            <Button onClick={reset}>Reset</Button>
            <Button icon={<RefreshIcon size={14} />} onClick={apply} disabled={problem !== null}>
              Refresh
            </Button>
            <div className="ml-auto w-32">
              <Select
                aria-label="Rows per page"
                size="sm"
                value={pageSize}
                onChange={(v) => {
                  setPageSize(v);
                  setCursors([undefined]);
                }}
                options={PAGE_SIZES}
              />
            </div>
          </div>
        </form>
      </Card>

      <TotalsCard
        stats={stats.data}
        loading={stats.loading}
        error={stats.error}
        onRetry={stats.reload}
      />

      <Card
        className="mb-4"
        title="Export"
        description="Exports the events the filter above matches, oldest or newest first as chosen, streamed by the server (a long history does not have to fit in memory). Each export is written to the audit log. Text that a spreadsheet would run as a formula is prefixed with an apostrophe."
      >
        <div className="flex flex-wrap items-end gap-3 p-4">
          <Select
            label="CSV format"
            value={flavour}
            onChange={(v) => setFlavour(v as CsvFlavour)}
            options={CSV_FLAVOURS}
            className="w-full max-w-sm"
          />
          <ExportLink href={csv} label="Export CSV" />
          <ExportLink href={jsonl} label="Export JSON Lines" />
        </div>
      </Card>

      <Card>
        <LoadState loading={page.loading} error={page.error} onRetry={page.reload} />
        {page.data && events.length === 0 && (
          <div className="p-4">
            <EmptyState title="No matching events">
              Widen the time range or clear a filter. Events older than the retention period are
              deleted.
            </EmptyState>
          </div>
        )}
        {page.data && events.length > 0 && (
          <div className="overflow-x-auto">
            <table className="w-full min-w-[52rem] text-left text-sm" aria-label="Decoder events">
              <thead>
                <tr className="border-b border-border text-xs text-fg-muted">
                  <th scope="col" className="w-8 px-2 py-2">
                    <span className="sr-only">Details</span>
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Time
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Device / VFO
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Frequency
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Plugin
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Type
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Message
                  </th>
                </tr>
              </thead>
              <tbody>
                {events.map((ev) => (
                  <EventRows
                    key={ev.id}
                    ev={ev}
                    open={expanded === ev.id}
                    onToggle={() => setExpanded(expanded === ev.id ? null : ev.id)}
                  />
                ))}
              </tbody>
            </table>
          </div>
        )}
        <div className="flex items-center justify-between gap-2 border-t border-border px-4 py-2.5">
          <span className="text-xs text-fg-muted">
            Page {cursors.length}
            {page.data ? ` · ${events.length} events` : ""}
          </span>
          <div className="flex gap-2">
            <Button
              size="sm"
              disabled={cursors.length <= 1}
              onClick={() => setCursors((c) => c.slice(0, -1))}
            >
              {applied.order === "oldest" ? "Older" : "Newer"}
            </Button>
            <Button
              size="sm"
              disabled={next === null}
              onClick={() => next !== null && setCursors((c) => [...c, next])}
            >
              {applied.order === "oldest" ? "Newer" : "Older"}
            </Button>
          </div>
        </div>
      </Card>
    </div>
  );
}

function OverviewCard({
  overview,
  error,
}: {
  overview: HistoryOverview | null;
  error: string | null;
}) {
  return (
    <Card
      className="mb-4"
      title="Stored history"
      description="The table behind this page, for all devices."
    >
      <div className="flex flex-col gap-3 p-4 text-sm" data-testid="history-overview">
        {error !== null && <p className="text-danger">{error}</p>}
        {overview !== null && (
          <>
            <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-2 lg:grid-cols-4">
              <Fact k="Stored events">{GROUP(overview.rows)}</Fact>
              <Fact k="Covers">
                {overview.oldestMs === null || overview.newestMs === null
                  ? "nothing yet"
                  : `${formatDateTime(overview.oldestMs)} to ${formatDateTime(overview.newestMs)}`}
              </Fact>
              <Fact k="Disk use (table and indexes)">{formatBytes(overview.storageBytes)}</Fact>
              <Fact k="Retention">
                {overview.retention === null
                  ? "not reported yet"
                  : overview.retention.days === 0
                    ? "kept without limit"
                    : `${overview.retention.days} days`}
              </Fact>
            </dl>
            <p className="text-xs text-fg-muted">
              Old events are deleted by the worker once an hour. The period is the environment
              variable{" "}
              <code className="font-mono">
                {overview.retention?.env ?? "SUPERHET_EVENT_RETENTION_DAYS"}
              </code>{" "}
              of the worker (default 30, <code className="font-mono">0</code> keeps everything);
              change it in your <code className="font-mono">.env</code> and restart the worker.
              {overview.retention !== null &&
                ` Whatever the period, at most ${GROUP(overview.retention.maxRows)} events are kept (the oldest go first).`}{" "}
              Export what you need to keep before it expires.
            </p>
          </>
        )}
      </div>
    </Card>
  );
}

function TotalsCard({
  stats,
  loading,
  error,
  onRetry,
}: {
  stats: HistoryStats | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  const [all, setAll] = useState(false);
  const days = useMemo(() => {
    const byDay = new Map<string, { total: number; parts: { source: string; count: number }[] }>();
    for (const row of stats?.byDay ?? []) {
      const entry = byDay.get(row.day) ?? { total: 0, parts: [] };
      entry.total += row.count;
      entry.parts.push({ source: row.source, count: row.count });
      byDay.set(row.day, entry);
    }
    return [...byDay.entries()];
  }, [stats]);
  const shown = all ? days : days.slice(0, DAY_ROWS_SHOWN);
  return (
    <Card className="mb-4" title="Totals for this filter">
      <div className="flex flex-col gap-3 p-4 text-sm" data-testid="history-totals">
        <LoadState loading={loading} error={error} onRetry={onRetry} />
        {stats !== null && (
          <>
            <p>
              <span className="text-lg font-semibold num">{GROUP(stats.total)}</span>{" "}
              <span className="text-fg-muted">matching events</span>
            </p>
            {stats.bySource.length > 0 && (
              <ul className="flex flex-wrap gap-2" aria-label="Events per plugin">
                {stats.bySource.map((s) => (
                  <li key={s.source}>
                    <Badge tone="accent">
                      {shortSource(s.source)} · {GROUP(s.count)}
                    </Badge>
                  </li>
                ))}
              </ul>
            )}
            {shown.length > 0 && (
              <table className="w-full max-w-2xl text-left text-xs" aria-label="Events per day">
                <thead>
                  <tr className="border-b border-border text-fg-muted">
                    <th scope="col" className="px-2 py-1 font-medium">
                      Day (UTC)
                    </th>
                    <th scope="col" className="px-2 py-1 font-medium">
                      Events
                    </th>
                    <th scope="col" className="px-2 py-1 font-medium">
                      Per plugin
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map(([day, entry]) => (
                    <tr key={day} className="border-b border-border/60">
                      <td className="px-2 py-1 font-mono">{day}</td>
                      <td className="px-2 py-1 num">{GROUP(entry.total)}</td>
                      <td className="px-2 py-1 text-fg-muted">
                        {entry.parts
                          .map((p) => `${shortSource(p.source)} ${GROUP(p.count)}`)
                          .join(", ")}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
            {days.length > DAY_ROWS_SHOWN && (
              <div>
                <Button size="sm" onClick={() => setAll(!all)}>
                  {all ? "Show fewer days" : `Show all ${days.length} days`}
                </Button>
              </div>
            )}
          </>
        )}
      </div>
    </Card>
  );
}

function Fact({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <div>
      <dt className="text-xs text-fg-muted">{k}</dt>
      <dd className="font-medium num">{children}</dd>
    </div>
  );
}

/** Download link styled like a button (an attachment response; the cookie rides along). */
function ExportLink({ href, label }: { href: string; label: string }) {
  return (
    <a
      href={href}
      download
      className={cn(
        "focus-ring inline-flex shrink-0 items-center justify-center rounded-md font-medium",
        "transition-colors duration-150",
        BUTTON_VARIANT.secondary,
        BUTTON_SIZE.md,
      )}
    >
      <DownloadIcon size={14} />
      {label}
    </a>
  );
}

function EventRows({
  ev,
  open,
  onToggle,
}: {
  ev: HistoryEvent;
  open: boolean;
  onToggle: () => void;
}) {
  const raw = JSON.stringify({ id: ev.id, ts_ms: ev.tsMs, ...rawFields(ev) }, null, 2);
  return (
    <>
      <tr className="border-b border-border/60 align-top hover:bg-surface-2/60">
        <td className="px-2 py-2">
          <PlainButton
            aria-expanded={open}
            aria-label={`${open ? "Hide" : "Show"} details of event ${ev.id}`}
            onClick={onToggle}
            className="grid size-6 place-items-center rounded text-fg-subtle hover:text-fg"
          >
            <ChevronRightIcon
              size={14}
              className={cn("transition-transform", open && "rotate-90")}
            />
          </PlainButton>
        </td>
        <td className="px-2 py-2 font-mono text-xs whitespace-nowrap text-fg-muted num">
          {formatDateTime(ev.tsMs)}.{String(ev.tsMs % 1000).padStart(3, "0")}
        </td>
        <td className="px-2 py-2 text-xs whitespace-nowrap">
          {ev.device}
          {ev.vfo !== null && <span className="text-fg-muted"> · VFO {ev.vfo}</span>}
        </td>
        <td className="px-2 py-2 font-mono text-xs whitespace-nowrap num">
          {ev.freqHz === null ? "—" : `${formatMhz(ev.freqHz)} MHz`}
        </td>
        <td className="px-2 py-2 text-xs" title={ev.source}>
          {shortSource(ev.source)}
        </td>
        <td className="px-2 py-2 font-mono text-xs">{ev.kind}</td>
        <td className="max-w-md px-2 py-2 break-words" title={ev.value}>
          {ev.value === "" ? "—" : ev.value}
        </td>
      </tr>
      {open && (
        <tr className="border-b border-border/60 bg-surface-2/50">
          <td />
          <td colSpan={6} className="px-2 py-3">
            <dl className="grid gap-x-6 gap-y-1 text-xs sm:grid-cols-[auto_1fr]">
              <dt className="text-fg-muted">Event</dt>
              <dd className="font-mono">#{ev.id}</dd>
              <dt className="text-fg-muted">Plugin</dt>
              <dd className="font-mono break-all">{ev.source}</dd>
              <dt className="text-fg-muted">Raw JSON</dt>
              <dd>
                <pre
                  className="max-h-96 overflow-auto font-mono whitespace-pre-wrap break-all"
                  data-testid={`raw-${ev.id}`}
                >
                  {raw}
                </pre>
                <Button size="sm" className="mt-2" onClick={() => void copyText(raw, "Event JSON")}>
                  Copy JSON
                </Button>
              </dd>
            </dl>
          </td>
        </tr>
      )}
    </>
  );
}

/** The stored fields of an event as the API returns them, for the detail view. */
function rawFields(ev: HistoryEvent): Record<string, unknown> {
  return {
    device: ev.device,
    vfo: ev.vfo,
    freq_hz: ev.freqHz,
    mode: ev.mode,
    kind: ev.kind,
    source: ev.source,
    value: ev.value,
    meta: ev.meta,
  };
}
