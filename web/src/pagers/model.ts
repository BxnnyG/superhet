// Pager traffic per address (POCSAG RIC, FLEX capcode), aggregated from the decoder events. Pure.
// The content is private communication: it is only shown where the log itself is shown.

import type { DecoderEvent } from "../decoders/events";
import { eventData } from "../decoders/render";

/** Addresses kept (newest heard first). */
export const MAX_ADDRESSES = 500;
/** Messages kept per address. */
export const MAX_MESSAGES = 20;

export interface Page {
  id: number;
  tsMs: number;
  message: string;
  kind: string | null;
  fn: number | null;
  /** FLEX: "more" or "last" of a message split over frames. */
  fragment: string | null;
  /** FLEX message number (newer multimon-ng). */
  number: number | null;
}

export interface Address {
  key: string;
  protocol: "pocsag" | "flex";
  address: number;
  count: number;
  lastMs: number;
  /** POCSAG function codes seen. */
  functions: number[];
  bauds: number[];
  /** Newest first. */
  messages: Page[];
}

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);

const add = (list: number[], value: number | null) => {
  if (value !== null && !list.includes(value)) list.push(value);
};

/** The addresses one page was sent to (several for a FLEX group call). */
function addressesOf(kind: string, d: Record<string, unknown>): number[] {
  if (kind === "pocsag.message") {
    const a = num(d.address);
    return a === null ? [] : [a];
  }
  const group = Array.isArray(d.capcodes) ? d.capcodes.flatMap((c) => num(c) ?? []) : [];
  const own = num(d.capcode);
  return group.length > 0 ? [...new Set(group)] : own === null ? [] : [own];
}

export function pagerAddresses(events: readonly DecoderEvent[]): Address[] {
  const sorted = events
    .filter((e) => e.kind === "pocsag.message" || e.kind === "flex.message")
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);
  const byKey = new Map<string, Address>();
  for (const e of sorted) {
    const d = eventData(e);
    const protocol = e.kind === "flex.message" ? "flex" : "pocsag";
    for (const address of addressesOf(e.kind, d)) {
      const key = `${protocol}:${address}`;
      let a = byKey.get(key);
      if (a === undefined) {
        a = {
          key,
          protocol,
          address,
          count: 0,
          lastMs: e.tsMs,
          functions: [],
          bauds: [],
          messages: [],
        };
        byKey.set(key, a);
      }
      a.count += 1;
      a.lastMs = e.tsMs;
      add(a.functions, num(d.function));
      add(a.bauds, num(d.baud));
      const fragment = str(d.fragment);
      a.messages.unshift({
        id: e.id,
        tsMs: e.tsMs,
        message: typeof d.message === "string" ? d.message : e.value,
        kind: str(d.kind),
        fn: num(d.function),
        fragment: fragment === "complete" ? null : fragment,
        number: num(d.message_number),
      });
      if (a.messages.length > MAX_MESSAGES) a.messages.pop();
    }
  }
  return [...byKey.values()].sort((a, b) => b.lastMs - a.lastMs).slice(0, MAX_ADDRESSES);
}
