import { useCallback, useMemo, useState } from "react";
import { Card, LoadState, useNow } from "../admin/common";
import { useLoad } from "../admin/useLoad";
import { describeHttpError } from "../http";
import {
  Alert,
  Badge,
  Button,
  ConfirmDialog,
  DownloadIcon,
  PlainButton,
  Select,
  TextField,
  TrashIcon,
  toasts,
} from "../ui";
import type { ChannelQuery, SurveyApi, SurveyChannel } from "./api";
import { listName, type AddResult, type ListResult } from "./bookmarks";
import { classTone, confidenceText, formatAgo, formatMhz, percent, vfoModeOf } from "./model";

/** What the "tune here" and "start decoder here" buttons do (the section wires them up). */
export interface ChannelActions {
  tune(channel: SurveyChannel): Promise<void>;
  decode(channel: SurveyChannel): Promise<void>;
  /** Save the channel as a bookmark, optionally flagged for the scanner. */
  bookmark(channel: SurveyChannel, scan: boolean): Promise<AddResult>;
  /** A scanner list (bookmark group) from every channel `query` matches. */
  scannerList(query: ChannelQuery, name: string): Promise<ListResult>;
}

const PAGE = 50;

const SORTS = [
  { value: "freq", label: "Frequency" },
  { value: "last_seen", label: "Last seen" },
  { value: "occupancy", label: "Occupancy" },
  { value: "level", label: "Level" },
  { value: "confidence", label: "Confidence" },
];

const CONFIDENCE = [
  { value: "0", label: "Any confidence" },
  { value: "0.5", label: "At least 50 %" },
  { value: "0.8", label: "At least 80 %" },
];

const SEEN = [
  { value: "0", label: "Ever seen" },
  { value: "3600", label: "Last hour" },
  { value: "86400", label: "Last 24 hours" },
  { value: "604800", label: "Last 7 days" },
];

const CONFIRMED = [
  { value: "any", label: "Confirmed or not" },
  { value: "yes", label: "Confirmed by a decoder probe" },
  { value: "no", label: "Not confirmed" },
];

const OCCUPANCY = [
  { value: "0", label: "Any occupancy" },
  { value: "0.01", label: "At least 1 %" },
  { value: "0.1", label: "At least 10 %" },
  { value: "0.5", label: "At least 50 %" },
];

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

function Bars({
  values,
  labels,
  title,
}: {
  values: Array<number | null>;
  labels: string[];
  title: string;
}) {
  return (
    <figure className="min-w-0">
      <figcaption className="mb-1 text-xs text-fg-muted">{title}</figcaption>
      <div className="flex h-12 items-end gap-px" role="img" aria-label={title}>
        {values.map((v, i) => (
          <div
            key={labels[i] ?? i}
            title={`${labels[i] ?? i}: ${v === null ? "not observed" : percent(v)}`}
            className="flex-1 rounded-sm bg-accent/70"
            style={{
              height: `${v === null ? 2 : Math.max(4, Math.round(v * 100))}%`,
              opacity: v === null ? 0.25 : 1,
            }}
          />
        ))}
      </div>
    </figure>
  );
}

function Detail({
  api,
  device,
  channel,
  actions,
  onRemoved,
}: {
  api: SurveyApi;
  device: string;
  channel: SurveyChannel;
  actions: ChannelActions;
  onRemoved: () => void;
}) {
  const load = useCallback(() => api.channel(device, channel.id), [api, device, channel.id]);
  const { data, error, loading } = useLoad(load);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const c = data ?? channel;
  const mode = vfoModeOf(c.suggest.mode);
  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      toasts.push({ tone: "danger", title: "Action failed", body: describeHttpError(e) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="grid gap-4 border-t border-border bg-surface-0 p-4">
      <LoadState loading={loading && !data} error={error} />
      <div className="flex flex-wrap gap-2">
        <Button
          size="sm"
          variant="primary"
          disabled={busy || mode === null}
          title={mode === null ? "This service cannot be listened to directly" : undefined}
          onClick={() => void run(() => actions.tune(c))}
        >
          Tune here
        </Button>
        <Button
          size="sm"
          disabled={busy || c.suggest.pluginId === null}
          title={
            c.suggest.pluginId === null ? "No first-party decoder for this service" : undefined
          }
          onClick={() => void run(() => actions.decode(c))}
        >
          Start decoder here
        </Button>
        <Button
          size="sm"
          disabled={busy}
          onClick={() =>
            void run(async () => {
              const r = await actions.bookmark(c, false);
              toasts.push({
                tone: "success",
                title: r === "added" ? "Bookmark added" : "Already in the bookmarks",
              });
            })
          }
        >
          Add to bookmarks
        </Button>
        <Button
          size="sm"
          disabled={busy || mode === null}
          title={mode === null ? "The scanner cannot tune this service" : undefined}
          onClick={() =>
            void run(async () => {
              const r = await actions.bookmark(c, true);
              toasts.push({
                tone: "success",
                title: r === "exists" ? "Already in the scanner list" : "Added to the scanner list",
                body: "Bookmarks marked for scanning are scanned in the Scanner tab.",
              });
            })
          }
        >
          Add to scanner list
        </Button>
        <Button
          size="sm"
          variant="danger"
          icon={<TrashIcon size={14} />}
          onClick={() => setConfirm(true)}
        >
          Forget
        </Button>
      </div>
      <div className="grid gap-4 md:grid-cols-2">
        <div>
          <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">
            Why this result
          </h3>
          <ul className="grid gap-1 text-sm">
            {c.evidence.map((e, i) => (
              <li key={`${e.kind}-${i}`} className="flex gap-2">
                <Badge tone={e.kind === "probe" ? "success" : "neutral"}>{e.kind}</Badge>
                <span className="min-w-0 break-words text-fg-muted">{e.detail}</span>
              </li>
            ))}
          </ul>
          {c.alternatives.length > 0 && (
            <p className="mt-2 text-xs text-fg-muted">
              Also considered:{" "}
              {c.alternatives.map((a) => `${a.cls} (${confidenceText(a.confidence)})`).join(", ")}
            </p>
          )}
        </div>
        <div className="grid gap-3">
          <Bars
            title="Occupancy by hour of day (UTC)"
            values={c.byHour}
            labels={Array.from({ length: 24 }, (_, h) => `${String(h).padStart(2, "0")}:00`)}
          />
          <Bars title="Occupancy by weekday" values={c.byWeekday} labels={WEEKDAYS} />
          <p className="text-xs text-fg-muted">
            Seen {c.observations} times, active {Math.round(c.activeS)} s of{" "}
            {Math.round(c.observedS)} s observed. First seen{" "}
            {new Date(c.firstSeenMs).toLocaleString()}.
          </p>
        </div>
      </div>
      {confirm && (
        <ConfirmDialog
          title="Forget this channel?"
          confirmLabel="Forget"
          confirmVariant="danger"
          onCancel={() => setConfirm(false)}
          onConfirm={() => {
            setConfirm(false);
            void run(async () => {
              await api.removeChannel(device, c.id);
              onRemoved();
            });
          }}
        >
          {formatMhz(c.freqHz)} ({c.label}) is removed from the map. It is added again when it is
          seen again.
        </ConfirmDialog>
      )}
    </div>
  );
}

export function ChannelsCard({
  api,
  device,
  actions,
  refreshKey,
}: {
  api: SurveyApi;
  device: string;
  actions: ChannelActions;
  /** Changes when the list should reload (a survey report arrived). */
  refreshKey: number;
}) {
  const [q, setQ] = useState("");
  const [cls, setCls] = useState("");
  const [minConf, setMinConf] = useState("0");
  const [minOcc, setMinOcc] = useState("0");
  const [seen, setSeen] = useState("0");
  const [confirmed, setConfirmed] = useState("any");
  const [listing, setListing] = useState(false);
  const [listBusy, setListBusy] = useState(false);
  const [sort, setSort] = useState<ChannelQuery["sort"]>("freq");
  const [desc, setDesc] = useState(false);
  const [page, setPage] = useState(0);
  const [open, setOpen] = useState<number | null>(null);
  const now = useNow(30_000);

  const query = useMemo<ChannelQuery>(
    () => ({
      q: q.trim() === "" ? undefined : q.trim(),
      classes: cls.trim() === "" ? undefined : cls.split(",").map((c) => c.trim()),
      minConfidence: Number(minConf) > 0 ? Number(minConf) : undefined,
      minOccupancy: Number(minOcc) > 0 ? Number(minOcc) : undefined,
      seenWithinS: Number(seen) > 0 ? Number(seen) : undefined,
      confirmed: confirmed === "any" ? undefined : confirmed === "yes",
      sort,
      desc,
    }),
    [q, cls, minConf, minOcc, seen, confirmed, sort, desc],
  );
  const load = useCallback(
    (signal: AbortSignal) => {
      void refreshKey;
      return api.channels(device, { ...query, limit: PAGE, offset: page * PAGE }, signal);
    },
    [api, device, query, page, refreshKey],
  );
  const { data, error, loading, reload } = useLoad(load, 30_000);
  const total = data?.total ?? 0;
  const pages = Math.max(1, Math.ceil(total / PAGE));
  const filtered =
    Object.values({ q, cls }).some((v) => v !== "") ||
    [minConf, minOcc, seen].some((v) => v !== "0") ||
    confirmed !== "any";
  const classes = query.classes ?? [];
  const makeList = async () => {
    setListBusy(true);
    try {
      const r = await actions.scannerList(query, listName(classes, new Date()));
      toasts.push({
        tone: r.added + r.flagged > 0 ? "success" : "info",
        title:
          r.groupName !== null
            ? `Scanner list "${r.groupName}" ${r.reused ? "updated" : "created"}`
            : r.flagged > 0
              ? "Existing bookmarks flagged for scanning"
              : "Nothing to add to a scanner list",
        body: `${r.groupName === null && r.flagged > 0 ? "No new channels, so no list was created. " : ""}${r.added} new bookmarks, ${r.flagged} existing ones flagged, ${r.already} already scanned, ${r.skipped} without a listening mode skipped.`,
      });
      setListing(false);
    } catch (e) {
      toasts.push({
        tone: "danger",
        title: "Creating the list failed",
        body: describeHttpError(e),
      });
    } finally {
      setListBusy(false);
    }
  };

  return (
    <Card
      title="Active channels"
      description="Everything the survey found, with the service it believes it is and how sure it is."
      actions={
        <div className="flex flex-wrap gap-2">
          <Button size="sm" disabled={total === 0} onClick={() => setListing(true)}>
            Scanner list from results
          </Button>
          {(["csv", "jsonl", "json"] as const).map((format) => (
            <a
              key={format}
              className="focus-ring inline-flex h-8 items-center gap-1.5 rounded-md border border-border-strong bg-surface-1 px-2.5 text-xs font-medium hover:bg-surface-2"
              href={api.exportUrl(device, format, query)}
              download
            >
              <DownloadIcon size={14} /> {format === "jsonl" ? "JSON Lines" : format.toUpperCase()}
            </a>
          ))}
        </div>
      }
    >
      <div className="grid gap-3 border-b border-border p-4 sm:grid-cols-2 lg:grid-cols-4">
        <TextField
          label="Search"
          value={q}
          onChange={(e) => {
            setQ(e.target.value);
            setPage(0);
          }}
          placeholder="Name or service"
        />
        <TextField
          label="Service ids"
          hint="Comma separated, e.g. tetra,pocsag"
          value={cls}
          onChange={(e) => {
            setCls(e.target.value);
            setPage(0);
          }}
        />
        <Select
          label="Confidence"
          options={CONFIDENCE}
          value={minConf}
          onChange={(v) => {
            setMinConf(v);
            setPage(0);
          }}
        />
        <Select
          label="Occupancy"
          options={OCCUPANCY}
          value={minOcc}
          onChange={(v) => {
            setMinOcc(v);
            setPage(0);
          }}
        />
        <Select
          label="Last seen"
          options={SEEN}
          value={seen}
          onChange={(v) => {
            setSeen(v);
            setPage(0);
          }}
        />
        <Select
          label="Protocol check"
          options={CONFIRMED}
          value={confirmed}
          onChange={(v) => {
            setConfirmed(v);
            setPage(0);
          }}
        />
        <Select
          label="Sort by"
          options={SORTS}
          value={sort ?? "freq"}
          onChange={(v) => setSort(v as ChannelQuery["sort"])}
        />
        <div className="flex items-end">
          <Button size="sm" onClick={() => setDesc((d) => !d)} aria-pressed={desc}>
            {desc ? "Descending" : "Ascending"}
          </Button>
        </div>
      </div>
      <LoadState loading={loading && !data} error={error} onRetry={reload} />
      {data && data.channels.length === 0 && (
        <p className="p-4 text-sm text-fg-muted">
          {filtered
            ? "No channel matches these filters."
            : "No channels yet. Start the survey; the first discovery sweep takes a while, and intermittent transmitters need long surveys."}
        </p>
      )}
      {data && data.channels.length > 0 && (
        <ul className="divide-y divide-border">
          {data.channels.map((c) => (
            <li key={c.id}>
              <PlainButton
                aria-expanded={open === c.id}
                className="grid w-full grid-cols-[1fr_auto] gap-x-3 gap-y-1 px-4 py-3 text-left hover:bg-surface-2 sm:grid-cols-[9rem_1fr_6rem_7rem_6rem]"
                onClick={() => setOpen(open === c.id ? null : c.id)}
              >
                <span className="font-mono text-sm tabular-nums">{formatMhz(c.freqHz)}</span>
                <span className="col-span-2 order-last flex min-w-0 flex-wrap items-center gap-2 sm:order-none sm:col-span-1">
                  <span className="truncate text-sm">{c.label}</span>
                  <Badge tone={classTone(c)}>{confidenceText(c.confidence)}</Badge>
                  {c.confirmed && <Badge tone="success">confirmed</Badge>}
                  <span className="text-xs text-fg-muted">
                    {Math.round(c.bandwidthHz / 100) / 10} kHz
                  </span>
                </span>
                <span
                  className="text-right text-sm tabular-nums sm:text-left"
                  title="Share of the observed time"
                >
                  {percent(c.occupancy)}
                </span>
                <span className="hidden text-sm text-fg-muted sm:block">
                  {formatAgo(c.lastSeenMs, now)}
                </span>
                <span className="hidden text-right text-sm tabular-nums text-fg-muted sm:block">
                  {c.medianDb === null ? "-" : `${c.medianDb.toFixed(0)} dBFS`}
                </span>
              </PlainButton>
              {open === c.id && (
                <Detail
                  api={api}
                  device={device}
                  channel={c}
                  actions={actions}
                  onRemoved={() => {
                    setOpen(null);
                    reload();
                  }}
                />
              )}
            </li>
          ))}
        </ul>
      )}
      {total > PAGE && (
        <div className="flex items-center justify-between border-t border-border px-4 py-2 text-sm">
          <Button
            size="sm"
            disabled={page === 0}
            onClick={() => setPage((p) => Math.max(0, p - 1))}
          >
            Previous
          </Button>
          <span className="text-fg-muted">
            Page {page + 1} of {pages} ({total} channels)
          </span>
          <Button size="sm" disabled={page + 1 >= pages} onClick={() => setPage((p) => p + 1)}>
            Next
          </Button>
        </div>
      )}
      {listing && (
        <ConfirmDialog
          title="Create a scanner list from these channels?"
          confirmLabel="Create list"
          busy={listBusy}
          onCancel={() => setListing(false)}
          onConfirm={() => void makeList()}
        >
          The {total} channels matching the current filters become bookmarks flagged for scanning,
          in a new group "{listName(classes, new Date())}". Channels you already have as a bookmark
          are flagged instead of duplicated; services the scanner cannot tune (TETRA, ADS-B, ...)
          are skipped. Tip: filter for confirmed POCSAG first.
        </ConfirmDialog>
      )}
      <Alert tone="info" className="m-4">
        The survey stores levels and timing only, never message content. Reception of some services
        (for example BOS radio) is restricted by law; this list shows where a signal is, not what it
        says.
      </Alert>
    </Card>
  );
}
