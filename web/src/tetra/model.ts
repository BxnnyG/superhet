// TETRA as the UI sees it: parsed from the plugin's status document (cell, calls on the air, whether
// the decoder and the user's ETSI codec are there) and from its events (the call log). Pure
// functions, no network (docs/plugins-tetra.md).

import { formatMhz } from "../decoders/events";
import { isRec, type Rec } from "../spectrum/api";

export const TETRA_PLUGIN_ID = "org.superhet.decoder.tetra";
export const TETRA_CALL_START = "tetra.call.start";
export const TETRA_CALL_END = "tetra.call.end";
export const TETRA_SDS = "tetra.sds";
export const TETRA_STATUS = "tetra.status";
export const TETRA_CELL = "tetra.cell";
export const TETRA_NEIGHBOUR = "tetra.neighbour";

export interface TetraCall {
  /** Id of the call (start time in Unix ms and the call identifier). */
  id: string;
  /** Call identifier of the signalling; null when the set-up was missed. */
  cid: number | null;
  /** Traffic channel (usage marker). */
  usage: number | null;
  /** Called party: the group (GSSI) of a group call. */
  dst: number | null;
  /** Calling party named by the set-up. */
  src: number | null;
  /** Party that last got the right to transmit. */
  talker: number | null;
  encrypted: boolean;
  /** Audio of this call is withheld (encrypted). */
  muted: boolean;
  /** Whether it is heard; null in events and while nothing can be heard. */
  audio: "heard" | "withheld" | "not-selected" | null;
  startedMs: number | null;
  durationMs: number | null;
  voiceMs: number | null;
  audioMs: number | null;
  /** release, lost, new-call or stop. */
  reason: string | null;
  detail: string | null;
  /** Set for a direct mode (DMO) call. */
  dmo: DmoRoute | null;
  /** individual, group, acknowledged-group or broadcast, as the set-up announced it. */
  callType: string | null;
  priority: number | null;
  duplex: boolean | null;
  endToEnd: boolean;
  encryptionMode: number | null;
  callOwner: boolean | null;
  txGrant: number | null;
  txRequestAllowed: boolean | null;
  notification: number | null;
  carrierHz: number | null;
  slots: number[];
  mcc: number | null;
  mnc: number | null;
  /** Direct mode: channel A or B and the level of the burst. */
  dmoChannel: string | null;
  levelDbfs: number | null;
}

/** How a direct mode transmission travels. */
export interface DmoRoute {
  via: "direct" | "repeater" | "gateway";
  /** 10-bit address of the repeater or gateway. */
  address: number | null;
}

/** A repeater's or gateway's presence signal. */
export interface DmoPresence extends DmoRoute {
  state: string;
  mcc: number | null;
  mnc: number | null;
}

export interface TetraCell {
  mcc: number;
  mnc: number;
  cc: number;
  la: number | null;
  dlHz: number | null;
  ulHz: number | null;
  /** unknown, none or air-interface. */
  encryption: "unknown" | "none" | "air-interface";
  encryptedSeen: boolean;
  services: string[];
  /** MAC encryption modes other than clear that were seen. */
  encryptionModes: number[];
  cckId: number | null;
  /** 1 low, 2 medium, 3 high. */
  load: number | null;
}

export interface TetraNeighbour {
  dlHz: number;
  ulHz: number | null;
  mcc: number | null;
  mnc: number | null;
  la: number | null;
  cellId: number | null;
  load: number | null;
  synced: boolean | null;
  lastSeenMs: number | null;
}

export interface TetraSlot {
  slot: number;
  use: string;
  lastSeenMs: number | null;
}

/** What a timeslot carried for a while. */
export interface TetraSegment {
  slot: number;
  /** Direct mode channel "A" or "B"; null in trunked mode. */
  channel: string | null;
  use: string;
  fromMs: number;
  /** null while it lasts. */
  toMs: number | null;
  /** The call in it; this and the three below are null when not known. */
  call: string | null;
  dst: number | null;
  talker: number | null;
  encrypted: boolean | null;
}

/** Which call is heard: the rule and the lists. */
export interface TetraVoiceSelection {
  mode: "auto" | "slot" | "ssi";
  /** Set when mode is slot. */
  slot: number | null;
  /** Set when mode is ssi. */
  ssi: number | null;
  blocked: number[];
  preferred: number[];
}

export type TetraSilence =
  | "disabled"
  | "no-codec"
  | "no-call"
  | "no-voice"
  | "hang"
  | "encrypted"
  | "slot-unknown"
  | "not-selected";

export interface TetraAudio {
  selection: TetraVoiceSelection;
  /** The call that is heard, and its timeslot when known. */
  call: string | null;
  slot: number | null;
  /** Why nothing is heard; null while a call is. */
  silent: TetraSilence | null;
}

/** A channel the cell assigned. */
export interface TetraChannel {
  dlHz: number;
  ssi: number | null;
  usage: number | null;
  slots: number[];
  direction: string | null;
  count: number;
  lastSeenMs: number | null;
}

export interface TetraSsi {
  ssi: number;
  kind: "group" | "subscriber" | "unknown";
  calls: number;
  messages: number;
  partner: number | null;
  /** What was heard last: a PDU name or a kind of event. */
  last: string | null;
  encrypted: boolean;
  lastHeardMs: number | null;
}

export interface TetraPdu {
  name: string;
  count: number;
  lastSeenMs: number | null;
}

/** Details of the signal; each is null while unknown. */
export interface TetraSignal {
  syncSinceMs: number | null;
  /** Trunked mode bursts per second. */
  burstRate: number | null;
  /** Direct mode: channel, timeslot, frame and level of the last synchronisation burst. */
  channel: string | null;
  slot: number | null;
  frame: number | null;
  levelDbfs: number | null;
}

/** Whether tetra-rx was found; "unused" in direct mode only operation. */
export interface TetraTool {
  state: "ready" | "missing" | "failed" | "unused" | "unknown";
  message: string | null;
  searched: string[];
  path: string | null;
}

/** Whether the user's ETSI codec was found and works. */
export interface TetraCodec {
  state: "ready" | "missing" | "failed" | "disabled" | "unknown";
  message: string | null;
  searched: string[];
  detail: string | null;
  dir: string | null;
}

export interface TetraStatus {
  tool: TetraTool;
  codec: TetraCodec;
  /** The decoder sees bursts of a cell or of direct mode. */
  sync: boolean;
  /** What it sees is direct mode. */
  dmoSync: boolean;
  presence: DmoPresence | null;
  /** Carrier offset the demodulator measured, Hz. */
  offsetHz: number | null;
  cell: TetraCell | null;
  neighbours: TetraNeighbour[];
  now: TetraCall[];
  last: TetraCall | null;
  calls: number;
  messages: number;
  signal: TetraSignal;
  slots: TetraSlot[];
  timeline: TetraSegment[];
  /** null when the plugin does not report it. */
  audio: TetraAudio | null;
  channels: TetraChannel[];
  ssis: TetraSsi[];
  pdus: TetraPdu[];
}

const NO_SIGNAL: TetraSignal = {
  syncSinceMs: null,
  burstRate: null,
  channel: null,
  slot: null,
  frame: null,
  levelDbfs: null,
};

export const EMPTY_STATUS: TetraStatus = {
  tool: { state: "unknown", message: null, searched: [], path: null },
  codec: { state: "unknown", message: null, searched: [], detail: null, dir: null },
  sync: false,
  dmoSync: false,
  presence: null,
  offsetHz: null,
  cell: null,
  neighbours: [],
  now: [],
  last: null,
  calls: 0,
  messages: 0,
  signal: NO_SIGNAL,
  slots: [],
  timeline: [],
  audio: null,
  channels: [],
  ssis: [],
  pdus: [],
};

const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const flag = (v: unknown): boolean | null => (typeof v === "boolean" ? v : null);
const numbers = (v: unknown): number[] =>
  Array.isArray(v) ? v.filter((n): n is number => typeof n === "number" && Number.isFinite(n)) : [];
const list = <T>(v: unknown, parse: (item: unknown) => T | null): T[] =>
  (Array.isArray(v) ? v : []).map(parse).filter((item): item is T => item !== null);
const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((s): s is string => typeof s === "string") : [];

/** The route of a direct mode call, message or presence signal; null for trunked mode. */
export function parseRoute(raw: Rec): DmoRoute | null {
  if (raw.via !== "direct" && raw.via !== "repeater" && raw.via !== "gateway") return null;
  return { via: raw.via, address: num(raw.repeater_address) ?? num(raw.gateway_address) };
}

/** "DMO direct", "DMO via repeater 613". */
export function routeLabel(route: DmoRoute): string {
  if (route.via === "direct") return "DMO direct";
  return `DMO via ${route.via}${route.address === null ? "" : ` ${route.address}`}`;
}

/** A call from an event's or the status document's data; null when it is not one. */
export function parseCall(raw: unknown): TetraCall | null {
  if (!isRec(raw)) return null;
  const id = str(raw.call);
  if (id === null) return null;
  return {
    id,
    cid: num(raw.cid),
    usage: num(raw.usage),
    dst: num(raw.dst),
    src: num(raw.src),
    talker: num(raw.talker),
    encrypted: raw.encrypted === true,
    muted: raw.muted === true,
    audio:
      raw.audio === "heard" || raw.audio === "withheld" || raw.audio === "not-selected"
        ? raw.audio
        : null,
    startedMs: num(raw.started_unix_ms),
    durationMs: num(raw.duration_ms),
    voiceMs: num(raw.voice_ms),
    audioMs: num(raw.audio_ms),
    reason: str(raw.reason),
    detail: str(raw.detail),
    dmo: parseRoute(raw),
    callType: str(raw.call_type),
    priority: num(raw.priority),
    duplex: flag(raw.duplex),
    endToEnd: raw.end_to_end === true,
    encryptionMode: num(raw.encryption_mode),
    callOwner: flag(raw.call_owner),
    txGrant: num(raw.tx_grant),
    txRequestAllowed: flag(raw.tx_request_allowed),
    notification: num(raw.notification),
    carrierHz: num(raw.carrier_hz),
    slots: numbers(raw.slots),
    mcc: num(raw.mcc),
    mnc: num(raw.mnc),
    dmoChannel: str(raw.channel),
    levelDbfs: num(raw.level_dbfs),
  };
}

function parsePresence(raw: unknown): DmoPresence | null {
  if (!isRec(raw)) return null;
  const route = parseRoute(raw);
  if (route === null) return null;
  return { ...route, state: str(raw.state) ?? "free", mcc: num(raw.mcc), mnc: num(raw.mnc) };
}

/** A cell from an event's or the status document's data. */
export function parseCell(raw: unknown): TetraCell | null {
  if (!isRec(raw)) return null;
  const mcc = num(raw.mcc);
  const mnc = num(raw.mnc);
  if (mcc === null || mnc === null) return null;
  const encryption =
    raw.encryption === "none" || raw.encryption === "air-interface" ? raw.encryption : "unknown";
  return {
    mcc,
    mnc,
    cc: num(raw.cc) ?? 0,
    la: num(raw.la),
    dlHz: num(raw.dl_hz),
    ulHz: num(raw.ul_hz),
    encryption,
    encryptedSeen: raw.encrypted_traffic_seen === true,
    services: strings(raw.services),
    encryptionModes: numbers(raw.encryption_modes),
    cckId: num(raw.cck_id),
    load: num(raw.load),
  };
}

export function parseNeighbour(raw: unknown): TetraNeighbour | null {
  if (!isRec(raw)) return null;
  const dlHz = num(raw.dl_hz);
  if (dlHz === null) return null;
  return {
    dlHz,
    ulHz: num(raw.ul_hz),
    mcc: num(raw.mcc),
    mnc: num(raw.mnc),
    la: num(raw.la),
    cellId: num(raw.cell_id),
    load: num(raw.load),
    synced: flag(raw.synced),
    lastSeenMs: num(raw.last_seen_unix_ms),
  };
}

function parseSlot(raw: unknown): TetraSlot | null {
  if (!isRec(raw)) return null;
  const slot = num(raw.slot);
  const use = str(raw.use);
  return slot === null || use === null
    ? null
    : { slot, use, lastSeenMs: num(raw.last_seen_unix_ms) };
}

function parseSegment(raw: unknown): TetraSegment | null {
  if (!isRec(raw)) return null;
  const slot = num(raw.slot);
  const use = str(raw.use);
  const fromMs = num(raw.from_unix_ms);
  if (slot === null || use === null || fromMs === null) return null;
  return {
    slot,
    channel: str(raw.channel),
    use,
    fromMs,
    toMs: num(raw.to_unix_ms),
    call: str(raw.call),
    dst: num(raw.dst),
    talker: num(raw.talker),
    encrypted: flag(raw.encrypted),
  };
}

const SILENCE: readonly TetraSilence[] = [
  "disabled",
  "no-codec",
  "no-call",
  "no-voice",
  "hang",
  "encrypted",
  "slot-unknown",
  "not-selected",
];

function parseAudio(raw: unknown): TetraAudio | null {
  if (!isRec(raw)) return null;
  const mode = raw.mode;
  if (mode !== "auto" && mode !== "slot" && mode !== "ssi") return null;
  return {
    selection: {
      mode,
      slot: num(raw.selected_slot),
      ssi: num(raw.selected_ssi),
      blocked: numbers(raw.blocked),
      preferred: numbers(raw.preferred),
    },
    call: str(raw.call),
    slot: num(raw.slot),
    silent: SILENCE.find((reason) => reason === raw.silent) ?? null,
  };
}

/**
 * The control message (`POST /plugin-instances/{id}/control`) that sets the selection while the
 * decoder runs; without `cmd` it is the config member `voice`.
 */
export function voiceMessage(selection: TetraVoiceSelection): Rec {
  const { mode, slot, ssi, blocked, preferred } = selection;
  return {
    cmd: "voice",
    mode,
    ...(mode === "slot" ? { slot } : {}),
    ...(mode === "ssi" ? { ssi } : {}),
    blocked,
    preferred,
  };
}

function parseChannel(raw: unknown): TetraChannel | null {
  if (!isRec(raw)) return null;
  const dlHz = num(raw.dl_hz);
  if (dlHz === null) return null;
  return {
    dlHz,
    ssi: num(raw.ssi),
    usage: num(raw.usage),
    slots: numbers(raw.slots),
    direction: str(raw.direction),
    count: num(raw.count) ?? 1,
    lastSeenMs: num(raw.last_seen_unix_ms),
  };
}

function parseSsi(raw: unknown): TetraSsi | null {
  if (!isRec(raw)) return null;
  const ssi = num(raw.ssi);
  if (ssi === null) return null;
  return {
    ssi,
    kind: raw.kind === "group" || raw.kind === "subscriber" ? raw.kind : "unknown",
    calls: num(raw.calls) ?? 0,
    messages: num(raw.messages) ?? 0,
    partner: num(raw.partner),
    last: str(raw.last),
    encrypted: raw.encrypted === true,
    lastHeardMs: num(raw.last_heard_unix_ms),
  };
}

function parsePdu(raw: unknown): TetraPdu | null {
  if (!isRec(raw)) return null;
  const name = str(raw.name);
  return name === null
    ? null
    : { name, count: num(raw.count) ?? 1, lastSeenMs: num(raw.last_seen_unix_ms) };
}

function parseTool(raw: unknown): TetraTool {
  if (!isRec(raw)) return EMPTY_STATUS.tool;
  const state =
    raw.state === "ready" ||
    raw.state === "missing" ||
    raw.state === "failed" ||
    raw.state === "unused"
      ? raw.state
      : "unknown";
  return {
    state,
    message: str(raw.message),
    searched: strings(raw.searched),
    path: str(raw.path),
  };
}

function parseCodec(raw: unknown): TetraCodec {
  if (!isRec(raw)) return EMPTY_STATUS.codec;
  const state =
    raw.state === "ready" ||
    raw.state === "missing" ||
    raw.state === "failed" ||
    raw.state === "disabled"
      ? raw.state
      : "unknown";
  return {
    state,
    message: str(raw.message),
    searched: strings(raw.searched),
    detail: str(raw.detail),
    dir: str(raw.dir),
  };
}

/** The `status` member of `GET /plugin-instances/{id}/status`. */
export function parseStatus(raw: unknown): TetraStatus {
  const reply = isRec(raw) ? raw : {};
  const doc: Rec = isRec(reply.status) ? reply.status : {};
  const signal: Rec = isRec(doc.signal) ? doc.signal : {};
  return {
    tool: parseTool(doc.tool),
    codec: parseCodec(doc.codec),
    sync: signal.sync === true,
    dmoSync: signal.sync === true && signal.mode === "dmo",
    presence: parsePresence(doc.presence),
    offsetHz: num(signal.offset_hz),
    cell: parseCell(doc.cell),
    neighbours: (Array.isArray(doc.neighbours) ? doc.neighbours : [])
      .map(parseNeighbour)
      .filter((n): n is TetraNeighbour => n !== null),
    now: (Array.isArray(doc.now) ? doc.now : [])
      .map(parseCall)
      .filter((c): c is TetraCall => c !== null),
    last: parseCall(doc.last),
    calls: num(doc.calls) ?? 0,
    messages: num(doc.messages) ?? 0,
    signal: {
      syncSinceMs: num(signal.sync_since_unix_ms),
      burstRate: num(signal.burst_rate),
      channel: str(signal.channel),
      slot: num(signal.slot),
      frame: num(signal.frame),
      levelDbfs: num(signal.level_dbfs),
    },
    slots: list(doc.slots, parseSlot),
    timeline: list(doc.timeline, parseSegment),
    audio: parseAudio(doc.audio),
    channels: list(doc.channels, parseChannel),
    ssis: list(doc.ssis, parseSsi),
    pdus: list(doc.pdus, parsePdu),
  };
}

/** "262/42": the network as MCC/MNC. */
export const networkLabel = (cell: { mcc: number; mnc: number }): string =>
  `${cell.mcc}/${cell.mnc}`;

/** "262/42 · LA 1 · CC 0 · 392.0125 MHz": what identifies the cell. */
export function cellLabel(cell: TetraCell): string {
  const parts = [networkLabel(cell)];
  if (cell.la !== null) parts.push(`LA ${cell.la}`);
  parts.push(`CC ${cell.cc}`);
  if (cell.dlHz !== null) parts.push(`${formatMhz(cell.dlHz)} MHz`);
  return parts.join(" · ");
}

/** The cell's encryption state in words. */
export function cellEncryptionLabel(cell: TetraCell): string | null {
  if (cell.encryption === "air-interface") return "air interface encryption on";
  if (cell.encryptedSeen) return "encrypted traffic seen";
  return null;
}

/** The calling party, or "?" when the set-up was not heard. */
export const sourceLabel = (call: TetraCall): string =>
  call.src === null ? "?" : String(call.src);

/** "GSSI 9001"-style: the called party (a group for a group call). */
export const targetLabel = (call: TetraCall): string =>
  call.dst === null ? "—" : String(call.dst);

/** "TCH 5": the traffic channel of the call. */
export const channelLabel = (call: TetraCall): string =>
  call.usage === null ? "" : `TCH ${call.usage}`;

/** "1.2 s", "34 s", "2 min 05 s". */
export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.round(ms / 100) / 10);
  if (total < 10) return `${total.toFixed(1)} s`;
  const secs = Math.round(total);
  if (secs < 60) return `${secs} s`;
  return `${Math.floor(secs / 60)} min ${String(secs % 60).padStart(2, "0")} s`;
}

/** Human text of a call's encryption state. */
export const encryptionLabel = (call: TetraCall): string =>
  call.encrypted ? "encrypted" : "clear";

/** "low", "medium", "high"; null while unknown. */
export const loadLabel = (load: number | null): string | null =>
  load === 1 ? "low" : load === 2 ? "medium" : load === 3 ? "high" : null;

const CALL_TYPES: Record<string, string> = {
  individual: "individual call",
  group: "group call",
  "acknowledged-group": "acknowledged group call",
  broadcast: "broadcast call",
};

const TX_GRANTS = ["granted", "not granted", "queued", "granted to another"];

/** What is known about a call beyond its parties, as label and value. */
export function callFacts(call: TetraCall): [string, string][] {
  const facts: [string, string | null][] = [
    ["Call type", call.callType === null ? null : (CALL_TYPES[call.callType] ?? call.callType)],
    [
      "Priority",
      call.priority === null
        ? null
        : call.priority === 15
          ? "15 (emergency)"
          : String(call.priority),
    ],
    ["Duplex", call.duplex === null ? null : call.duplex ? "duplex" : "simplex"],
    ["End-to-end encryption", call.endToEnd ? "announced" : null],
    ["Encryption mode", call.encryptionMode === null ? null : String(call.encryptionMode)],
    ["Transmission grant", call.txGrant === null ? null : (TX_GRANTS[call.txGrant] ?? null)],
    [
      "Transmit requests",
      call.txRequestAllowed === null ? null : call.txRequestAllowed ? "allowed" : "not allowed",
    ],
    ["Call owner", call.callOwner === null ? null : call.callOwner ? "yes" : "no"],
    ["Notification", call.notification === null ? null : String(call.notification)],
    ["Carrier", call.carrierHz === null ? null : `${formatMhz(call.carrierHz)} MHz`],
    ["Timeslots", call.slots.length === 0 ? null : call.slots.join(", ")],
    [
      "Network",
      call.mcc === null || call.mnc === null
        ? null
        : networkLabel({ mcc: call.mcc, mnc: call.mnc }),
    ],
    ["Channel", call.dmoChannel],
    ["Level", call.levelDbfs === null ? null : `${call.levelDbfs} dBFS`],
  ];
  return facts.filter((f): f is [string, string] => f[1] !== null);
}

/** "now", "12 s ago", "4 min ago", "2 h ago". */
export function ago(sinceMs: number | null, nowMs: number): string {
  if (sinceMs === null) return "—";
  const secs = Math.max(0, Math.round((nowMs - sinceMs) / 1000));
  if (secs < 3) return "now";
  if (secs < 60) return `${secs} s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
  return `${Math.floor(secs / 3600)} h ago`;
}
