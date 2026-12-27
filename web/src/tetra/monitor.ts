// What the TETRA monitor shows, worked out from the status document. Pure functions: timeline
// geometry, the voice selection behind the buttons, and the words for it all.

import type {
  TetraAudio,
  TetraCall,
  TetraSegment,
  TetraStatus,
  TetraVoiceSelection,
} from "./model";

export const SLOTS = [1, 2, 3, 4] as const;
/** Longest block or preference list the plugin accepts. */
export const MAX_VOICE_LIST = 64;

/** Direct mode shows one lane with channel A/B instead of four timeslots. */
export function isDirectMode(status: TetraStatus): boolean {
  if (status.dmoSync || status.tool.state === "unused") return true;
  return (
    !status.sync &&
    (status.presence !== null ||
      status.now.some((c) => c.dmo !== null) ||
      status.timeline.some((s) => s.channel !== null))
  );
}

export interface Block {
  segment: TetraSegment;
  /** Percent of the window. */
  left: number;
  width: number;
  /** Still going on. */
  open: boolean;
}

/** The segments of one lane within the window that ends at `nowMs`. */
export function laneBlocks(
  segments: readonly TetraSegment[],
  nowMs: number,
  windowMs: number,
): Block[] {
  const begin = nowMs - windowMs;
  const out: Block[] = [];
  for (const segment of segments) {
    const open = segment.toMs === null;
    // An error of the clock estimate must not push a new segment out of the picture.
    const to = Math.min(segment.toMs ?? nowMs, nowMs);
    const from = Math.min(Math.max(segment.fromMs, begin), nowMs);
    if (to < begin || (!open && to <= from)) continue;
    const width = Math.max(open ? 0.6 : 0, ((to - from) / windowMs) * 100);
    const left = Math.min(((from - begin) / windowMs) * 100, 100 - width);
    out.push({ segment, left, width, open });
  }
  return out;
}

/** The running segment of a timeslot. */
export const openSegment = (status: TetraStatus, slot: number): TetraSegment | null =>
  status.timeline.find((s) => s.slot === slot && s.channel === null && s.toMs === null) ?? null;

/** The call on a timeslot right now, when the decoder knows it. */
export function slotCall(status: TetraStatus, slot: number): TetraCall | null {
  const id = openSegment(status, slot)?.call;
  return (
    status.now.find((c) => c.id === id) ??
    status.now.find((c) => c.dmo === null && c.slots.includes(slot)) ??
    null
  );
}

/** Calls on the air that no lane can show: the cell did not say which timeslot they use. */
export const unplacedCalls = (status: TetraStatus): TetraCall[] =>
  status.now.filter(
    (c) => c.dmo === null && c.slots.length === 0 && !status.timeline.some((s) => s.call === c.id),
  );

/** A group call addresses a group, an individual call a radio. */
export function partyKind(
  status: TetraStatus,
  ssi: number,
  callType: string | null = null,
): "Group" | "Radio" {
  if (callType === "individual") return "Radio";
  return status.ssis.find((s) => s.ssi === ssi)?.kind === "subscriber" ? "Radio" : "Group";
}

/** "Group 9001", "Radio 2630001". */
export const partyName = (status: TetraStatus, ssi: number, callType: string | null = null) =>
  `${partyKind(status, ssi, callType)} ${ssi}`;

/**
 * Who speaks: the party last given the right to transmit, else the caller. In direct mode an
 * unnamed talker stays unnamed: the caller may not be the one transmitting.
 */
export const talkerOf = (call: TetraCall): number | null =>
  call.talker ?? (call.dmo === null ? call.src : null);

export const DEFAULT_SELECTION: TetraVoiceSelection = {
  mode: "auto",
  slot: null,
  ssi: null,
  blocked: [],
  preferred: [],
};

/** Back to following the calls; the lists stay. */
export const followCalls = (s: TetraVoiceSelection): TetraVoiceSelection => ({
  ...s,
  mode: "auto",
  slot: null,
  ssi: null,
});

/** A click on a timeslot holds it; a click on the held one lets go. */
export function toggleHold(s: TetraVoiceSelection, slot: number): TetraVoiceSelection {
  return isHeld(s, slot) ? followCalls(s) : { ...s, mode: "slot", slot, ssi: null };
}

export const isHeld = (s: TetraVoiceSelection, slot: number): boolean =>
  s.mode === "slot" && s.slot === slot;

/** Put an SSI on the preferred or blocked list, or take it off; it is never on both. */
export function toggleListed(
  s: TetraVoiceSelection,
  list: "preferred" | "blocked",
  ssi: number,
): TetraVoiceSelection {
  const other = list === "preferred" ? "blocked" : "preferred";
  const on = s[list].includes(ssi);
  return {
    ...s,
    [list]: on ? s[list].filter((n) => n !== ssi) : [...s[list], ssi].slice(0, MAX_VOICE_LIST),
    [other]: on ? s[other] : s[other].filter((n) => n !== ssi),
  };
}

export function sameSelection(a: TetraVoiceSelection, b: TetraVoiceSelection): boolean {
  const list = (x: number[], y: number[]) => x.length === y.length && x.every((n, i) => n === y[i]);
  return (
    a.mode === b.mode &&
    (a.mode !== "slot" || a.slot === b.slot) &&
    (a.mode !== "ssi" || a.ssi === b.ssi) &&
    list(a.blocked, b.blocked) &&
    list(a.preferred, b.preferred)
  );
}

/** The rule in words. */
export function selectionLabel(s: TetraVoiceSelection): string {
  if (s.mode === "slot") return `Holding timeslot ${s.slot}`;
  if (s.mode === "ssi") return `Only number ${s.ssi}`;
  return "Auto";
}

/** What is heard, or why nothing is. */
export function heardText(status: TetraStatus, audio: TetraAudio): string {
  const rule = audio.selection;
  if (audio.silent === null) {
    const call = status.now.find((c) => c.id === audio.call) ?? null;
    const parts = [audio.slot === null ? null : `timeslot ${audio.slot}`];
    if (call !== null) {
      if (call.dst !== null) parts.push(partyName(status, call.dst, call.callType));
      const talker = talkerOf(call);
      if (talker !== null) parts.push(`radio ${talker}`);
    }
    const what = parts.filter((p) => p !== null).join(" · ");
    return `${selectionLabel(rule)}: you hear ${what || "the call on the air"}`;
  }
  const held = rule.mode === "slot" ? `timeslot ${rule.slot}` : null;
  const only = rule.mode === "ssi" ? `number ${rule.ssi}` : null;
  const why: Record<NonNullable<TetraAudio["silent"]>, string> = {
    disabled: "voice decoding is switched off in this decoder's configuration",
    "no-codec": "the ETSI speech codec is not available",
    "no-call":
      held !== null
        ? `no call on the air, ${held} is held`
        : only !== null
          ? `no call on the air, waiting for ${only}`
          : "no call on the air",
    "no-voice": "the call has no speech on this carrier at the moment",
    hang: "waiting a moment for a reply in the conversation you just heard",
    encrypted: "the call is encrypted",
    "slot-unknown": `the cell did not say which timeslot the call uses, so it cannot be matched to ${held ?? "the held timeslot"}`,
    "not-selected":
      held !== null
        ? `no call on ${held}, the held one; other calls are on the air`
        : only !== null
          ? `${only} is not part of the calls on the air`
          : "every call on the air is from a blocked group or radio",
  };
  return `${selectionLabel(rule)}: nothing heard, ${why[audio.silent]}`;
}

/**
 * Colours per group, stable across reloads, readable in both themes. Amber is left to encryption.
 * Colour is never the only mark: blocks and buttons carry the number.
 */
const PALETTE = [
  "light-dark(#4f46e5, #818cf8)",
  "light-dark(#0f766e, #2dd4bf)",
  "light-dark(#be185d, #f472b6)",
  "light-dark(#0369a1, #38bdf8)",
  "light-dark(#4d7c0f, #a3e635)",
  "light-dark(#7e22ce, #c084fc)",
  "light-dark(#b91c1c, #fca5a5)",
];
export const ON_GROUP_COLOR = "light-dark(#ffffff, #0b0b12)";

export function groupColor(ssi: number): string {
  // Spread neighbouring numbers over the palette.
  const hash = Math.imul(ssi, 0x9e3779b1) >>> 8;
  return PALETTE[hash % PALETTE.length] ?? "currentColor";
}

/** "0:07", "12:40". */
export function clockDuration(ms: number): string {
  const secs = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
}

export const SLOT_USE: Record<string, string> = {
  unallocated: "Free",
  "assigned-control": "Assigned control channel",
  "common-control": "Control channel",
  reserved: "Reserved",
  traffic: "In use",
};

/** A downlink in sync brings about 71 bursts a second. */
export function reception(burstRate: number): "good" | "fair" | "weak" {
  return burstRate >= 64 ? "good" : burstRate >= 35 ? "fair" : "weak";
}

/** "82(TEXT)" as the decoder names a protocol, in words. */
export function protocolName(protocol: string | null): string {
  if (protocol === null) return "Short data message";
  const name = /^[0-9A-Fa-f]+\((.*)\)$/.exec(protocol)?.[1] ?? protocol;
  if (name === "TEXT" || name === "SIMPLE TEXT") return "Text message";
  if (name === "LIP" || name === "LOCATION") return "Position report";
  return `Data message (${name.toLowerCase()})`;
}
