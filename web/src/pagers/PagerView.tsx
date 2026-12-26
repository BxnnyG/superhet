// The "Addresses" view of the pager decoder: one row per RIC / capcode, expandable to its latest
// messages.

import { useMemo, useState } from "react";
import { ago } from "../digital/ago";
import { formatTime, type DecoderEvent } from "../decoders/events";
import { Badge, PlainButton, cn } from "../ui";
import { pagerAddresses, type Address, type Page } from "./model";

const ROW =
  "grid w-full grid-cols-[minmax(7rem,10rem)_4rem_7rem_6rem_minmax(0,1fr)] items-baseline gap-x-3 px-3 max-phone:grid-cols-[minmax(0,1fr)_3rem_6rem]";

export function PagerView({ events, nowMs }: { events: readonly DecoderEvent[]; nowMs: number }) {
  const all = useMemo(() => pagerAddresses(events), [events]);
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const q = query.trim().toLowerCase();
  const list = all.filter(
    (a) =>
      q === "" ||
      String(a.address).includes(q) ||
      a.messages.some((m) => m.message.toLowerCase().includes(q)),
  );
  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="pager-view">
      <div className="flex items-center gap-3 px-3 pb-1.5">
        <input
          type="search"
          aria-label="Filter address or text"
          placeholder="Filter address or text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          className="focus-ring h-7 w-64 max-w-full min-w-0 rounded-md border border-border bg-surface-2 px-2 text-sm text-fg"
        />
        <span className="num text-xs text-fg-subtle">
          {list.length} address{list.length === 1 ? "" : "es"}
        </span>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto" role="table" aria-label="Pager addresses">
        <div
          role="row"
          className={cn(
            ROW,
            "sticky top-0 z-10 border-b border-border bg-surface-1 py-1 text-[11px] font-semibold tracking-wider text-fg-subtle uppercase",
          )}
        >
          <span role="columnheader">Address</span>
          <span role="columnheader">Pages</span>
          <span role="columnheader">Heard</span>
          <span role="columnheader" className="max-phone:hidden">
            Function · baud
          </span>
          <span role="columnheader" className="max-phone:hidden">
            Last message
          </span>
        </div>
        {list.map((a) => (
          <Row
            key={a.key}
            a={a}
            nowMs={nowMs}
            open={open === a.key}
            onToggle={() => setOpen(open === a.key ? null : a.key)}
          />
        ))}
      </div>
    </div>
  );
}

const text = (p: Page | undefined): string =>
  p === undefined || p.message === "" ? "(empty)" : p.message;

function Row({
  a,
  nowMs,
  open,
  onToggle,
}: {
  a: Address;
  nowMs: number;
  open: boolean;
  onToggle: () => void;
}) {
  const facts = [...a.functions.map((f) => `F${f}`), ...a.bauds.map((b) => `${b} Bd`)].join(" · ");
  return (
    <div role="row" className="border-b border-border/60">
      <PlainButton
        aria-expanded={open}
        onClick={onToggle}
        className={cn(ROW, "focus-ring py-1 text-left text-sm hover:bg-surface-2")}
      >
        <span role="cell" className="flex min-w-0 items-center gap-1.5">
          <span className="num font-mono font-medium text-fg">{a.address}</span>
          {a.protocol === "flex" && <Badge tone="neutral">FLEX</Badge>}
        </span>
        <span role="cell" className="num text-fg">
          {a.count}
        </span>
        <span role="cell" className="text-xs text-fg-subtle">
          {ago(a.lastMs, nowMs)}
        </span>
        <span role="cell" className="num text-xs text-fg-muted max-phone:hidden">
          {facts}
        </span>
        <span
          role="cell"
          className="min-w-0 truncate text-fg-muted max-phone:col-span-3 max-phone:break-words max-phone:whitespace-normal"
        >
          {text(a.messages[0])}
        </span>
      </PlainButton>
      {open && (
        <ul aria-label={`Messages to ${a.address}`} className="bg-surface-2 px-3 py-1 text-sm">
          {facts !== "" && <li className="num hidden text-xs max-phone:block">{facts}</li>}
          {a.messages.map((m) => (
            <li key={m.id} className="flex gap-3 py-0.5">
              <span className="num shrink-0 text-xs text-fg-subtle">{formatTime(m.tsMs)}</span>
              <span className="min-w-0 break-words text-fg">{text(m)}</span>
              {m.fn !== null && <span className="num text-xs text-fg-subtle">F{m.fn}</span>}
              {m.fragment !== null && <Badge tone="neutral">fragment: {m.fragment}</Badge>}
              {m.number !== null && <span className="num text-xs text-fg-subtle">#{m.number}</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
