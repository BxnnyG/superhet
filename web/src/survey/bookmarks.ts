// From survey channels to bookmarks and scanner lists (the "Add to ..." actions). Pure helpers
// plus one orchestration function that takes the bookmark API, so the panel only wires buttons.

import type { BookmarkApi } from "../bookmarks/api";
import {
  DIGITAL_PROTOCOLS,
  NAME_MAX,
  newInput,
  type Bookmark,
  type BookmarkInput,
  type DigitalProtocol,
} from "../bookmarks/model";
import type { ChannelQuery, SurveyApi, SurveyChannel } from "./api";
import { formatMhz, vfoModeOf } from "./model";

/** Survey classes that are not a protocol id of the bookmark model. */
const ALIASES: Record<string, DigitalProtocol> = {
  ism433: "ism",
  ism868: "ism",
  pmr446_digital: "dmr",
};

/** The digital mode a survey class stands for, or null for analogue and unknown classes. */
export function digitalProtocolOf(cls: string): DigitalProtocol | null {
  const alias = ALIASES[cls];
  if (alias !== undefined) return alias;
  // Weak-signal modes are tuned in a channel, not found by a survey.
  const found = DIGITAL_PROTOCOLS.find((p) => p === cls);
  return found === undefined || found === "ft8" || found === "ft4" || found === "wspr"
    ? null
    : found;
}

/** The bookmark a survey channel becomes. `scan` flags it for the scanner. */
export function bookmarkFor(
  c: SurveyChannel,
  opts: { scan: boolean; groupId?: string | null } = { scan: false },
): BookmarkInput {
  const protocol = digitalProtocolOf(c.cls);
  const mhz = formatMhz(c.freqHz).replace(/ MHz$/, "");
  const how = c.confirmed
    ? "confirmed by a decoder probe"
    : `${Math.round(c.confidence * 100)} % sure`;
  return newInput({
    name: `${c.label} ${mhz}`.slice(0, NAME_MAX),
    freqHz: c.freqHz,
    mode: vfoModeOf(c.suggest.mode),
    bandwidthHz: c.suggest.bandwidthHz,
    tags: ["survey", c.cls],
    notes: `Found by the band survey (${how}).`,
    digital:
      protocol === null
        ? null
        : {
            protocol,
            timeslot: null,
            talkgroup: null,
            colourCode: null,
            mcc: null,
            mnc: null,
            decoderPluginId: c.suggest.pluginId,
          },
    groupId: opts.groupId ?? null,
    scan: { include: opts.scan, priority: null, dwellMs: null },
  });
}

/** How far apart two measurements of one channel may lie. */
function toleranceHz(c: SurveyChannel): number {
  const widths = [c.bandwidthHz, c.suggest.bandwidthHz].filter(
    (w): w is number => w !== null && w > 0,
  );
  const narrowest = widths.length === 0 ? 0 : Math.min(...widths);
  return Math.min(100_000, Math.max(500, narrowest / 2));
}

/**
 * The bookmark that already stands for a survey channel. The survey refines a frequency over time,
 * so it matches within a tolerance from the bandwidth: same mode and digital mode, or a bookmark
 * the survey made itself (its class may have been refined since). The nearest one wins.
 */
export function findChannelBookmark(
  existing: readonly Bookmark[],
  c: SurveyChannel,
): Bookmark | null {
  const input = bookmarkFor(c);
  const tolerance = toleranceHz(c);
  let best: Bookmark | null = null;
  for (const b of existing) {
    const off = Math.abs(b.freqHz - input.freqHz);
    const sameKind =
      b.tags.includes("survey") ||
      (b.mode === input.mode &&
        (b.digital?.protocol ?? null) === (input.digital?.protocol ?? null));
    if (off <= tolerance && sameKind && (best === null || off < Math.abs(best.freqHz - c.freqHz))) {
      best = b;
    }
  }
  return best;
}

export type AddResult = "added" | "updated" | "exists";

/**
 * Add one channel to the bookmarks. A bookmark of the same channel (frequency, mode, digital
 * mode) is reused: with `scan` it only gets the scanner flag, otherwise nothing changes.
 */
export async function addChannel(
  bookmarks: BookmarkApi,
  c: SurveyChannel,
  scan: boolean,
): Promise<AddResult> {
  const input = bookmarkFor(c, { scan });
  const same = findChannelBookmark(await bookmarks.list(), c);
  if (same === null) {
    await bookmarks.create(input);
    return "added";
  }
  if (scan && !same.scan.include) {
    await bookmarks.update(same.id, { scan: { ...same.scan, include: true } });
    return "updated";
  }
  return "exists";
}

export interface ListResult {
  /** Channels the survey query matched. */
  matched: number;
  /** New bookmarks in the group. */
  added: number;
  /** Existing bookmarks that only got the scanner flag. */
  flagged: number;
  /** Already in the scanner (nothing to do). */
  already: number;
  /** No listening mode (TETRA, ADS-B, ...): a scanner cannot tune them. */
  skipped: number;
  /** The group the new bookmarks went into; null when there were none to add. */
  groupName: string | null;
  /** The group existed before (a rerun the same day). */
  reused: boolean;
}

/** Most channels a bulk list takes (the scanner's own limit is 2000 channels per list). */
export const LIST_MAX = 2000;

/**
 * A scanner list from every channel that matches `query` (for example confirmed POCSAG): the
 * new ones become bookmarks flagged for scanning in the group `name` (reused if it exists),
 * existing bookmarks of the same channel are flagged instead of duplicated.
 */
export async function createScannerList(
  survey: SurveyApi,
  bookmarks: BookmarkApi,
  device: string,
  query: ChannelQuery,
  name: string,
): Promise<ListResult> {
  const channels: SurveyChannel[] = [];
  for (let offset = 0; channels.length < LIST_MAX; offset += 500) {
    const page = await survey.channels(device, {
      ...query,
      sort: "freq",
      desc: false,
      limit: 500,
      offset,
    });
    channels.push(...page.channels);
    if (page.channels.length < 500) break;
  }
  const usable = channels.slice(0, LIST_MAX).filter((c) => vfoModeOf(c.suggest.mode) !== null);
  const result: ListResult = {
    matched: channels.length,
    added: 0,
    flagged: 0,
    already: 0,
    skipped: channels.length - usable.length,
    groupName: null,
    reused: false,
  };
  if (usable.length === 0) return result;
  const existing = await bookmarks.list();
  const fresh: BookmarkInput[] = [];
  const toFlag: Bookmark[] = [];
  for (const c of usable) {
    const same = findChannelBookmark([...existing, ...fresh.map(asBookmark)], c);
    if (same === null) fresh.push(bookmarkFor(c, { scan: true }));
    else if (same.scan.include || same.id === "") result.already += 1;
    else if (!toFlag.includes(same)) toFlag.push(same);
  }
  if (fresh.length > 0) {
    const found = (await bookmarks.listGroups()).find((g) => g.name === name);
    const group = found ?? (await bookmarks.createGroup(name));
    result.groupName = name;
    result.reused = found !== undefined;
    result.added = await bookmarks.bulk(
      fresh.map((input) => ({ ...input, groupId: group.id })),
      false,
    );
  }
  for (const b of toFlag) {
    await bookmarks.update(b.id, { scan: { ...b.scan, include: true } });
    result.flagged += 1;
  }
  return result;
}

/** A not yet saved input as a bookmark, only to find duplicates within one batch. */
function asBookmark(input: BookmarkInput): Bookmark {
  return { ...input, id: "", createdMs: 0, updatedMs: 0 };
}

/** Name of the group of a bulk list, e.g. "Survey: POCSAG, TETRA (2026-12-22)". */
export function listName(classes: readonly string[], now: Date): string {
  const what =
    classes.length === 0 ? "all channels" : classes.map((c) => c.toUpperCase()).join(", ");
  return `Survey: ${what} (${now.toISOString().slice(0, 10)})`.slice(0, 60);
}
