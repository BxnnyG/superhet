// DRM (Digital Radio Mondiale) as the UI sees it: parsed from the plugin's status document (the
// station on the air, its text message, the mode and the signal quality) and its events. Pure
// functions, no network (docs/plugins-drm.md).

import { isRec, type Rec } from "../spectrum/api";

export const DRM_PLUGIN_ID = "org.superhet.decoder.drm";
export const DRM_SIGNAL = "drm.signal";
export const DRM_MODE = "drm.mode";
export const DRM_SERVICE = "drm.service";
export const DRM_TEXT = "drm.text";
/** The event kinds the log shows. */
export const DRM_LOG_KINDS: readonly string[] = [DRM_SIGNAL, DRM_SERVICE, DRM_TEXT, DRM_MODE];

/** Dream's tool states plus "unknown" for a document without the member. */
export type DrmToolState = "ready" | "missing" | "unsupported" | "failed" | "unknown";

export interface DrmTool {
  state: DrmToolState;
  message: string | null;
  detail: string | null;
  searched: string[];
  path: string | null;
  /** The FAAD2 DRM library (AAC) was found: ready, missing or unknown (not reported yet). */
  aac: "ready" | "missing" | "unknown";
  /** Dream can decode xHE-AAC (built with fdk-aac). */
  xheAac: boolean;
}

export interface DrmService {
  index: number;
  id: string;
  label: string;
  audio: boolean;
  /** AAC, HE-AAC, HE-AAC v2, xHE-AAC, Opus; empty for data services. */
  codec: string;
  stereo: boolean;
  bitrateKbps: number | null;
  /** The service the plugin decodes and plays. */
  selected: boolean;
  /** This Dream can decode the service's coding. */
  playable: boolean;
}

export interface DrmMode {
  /** A to D. */
  robustness: string;
  bandwidthKhz: number | null;
  interleaver: string;
  sdcMode: string;
  mscMode: string;
  protectionA: number;
  protectionB: number;
  audioServices: number;
  dataServices: number;
}

export interface DrmSignal {
  snrDb: number | null;
  merDb: number | null;
  dopplerHz: number | null;
  delayMs: number | null;
  wmerDb: number | null;
  /** Position of the DC carrier in the input. */
  dcFreqHz: number | null;
  sampleOffsetHz: number | null;
}

/** One stage of the receiver: nothing yet, working, CRC error, data error. */
export type StageState = "none" | "ok" | "crc" | "error";

export interface DrmStages {
  io: StageState;
  time: StageState;
  frame: StageState;
  fac: StageState;
  sdc: StageState;
  msc: StageState;
}

export interface DrmStatus {
  tool: DrmTool;
  locked: boolean;
  signal: DrmSignal | null;
  stages: DrmStages | null;
  mode: DrmMode | null;
  services: DrmService[];
  text: string | null;
  /** Time of the multiplex, UTC, `YYYY-MM-DDTHH:MM`. */
  timeUtc: string | null;
  ifLevelDb: number | null;
}

export const EMPTY_STATUS: DrmStatus = {
  tool: {
    state: "unknown",
    message: null,
    detail: null,
    searched: [],
    path: null,
    aac: "unknown",
    xheAac: false,
  },
  locked: false,
  signal: null,
  stages: null,
  mode: null,
  services: [],
  text: null,
  timeUtc: null,
  ifLevelDb: null,
};

const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);

function parseTool(raw: unknown): DrmTool {
  if (!isRec(raw)) return EMPTY_STATUS.tool;
  const state: DrmToolState =
    raw.state === "ready" ||
    raw.state === "missing" ||
    raw.state === "unsupported" ||
    raw.state === "failed"
      ? raw.state
      : "unknown";
  const codecs = isRec(raw.codecs) ? raw.codecs : {};
  return {
    state,
    message: str(raw.message),
    detail: str(raw.detail),
    searched: Array.isArray(raw.searched)
      ? raw.searched.filter((s): s is string => typeof s === "string")
      : [],
    path: str(raw.path),
    aac: codecs.aac === "ready" || codecs.aac === "missing" ? codecs.aac : "unknown",
    xheAac: codecs.xhe_aac === true,
  };
}

const STAGES: readonly StageState[] = ["none", "ok", "crc", "error"];
const stage = (v: unknown): StageState => STAGES.find((s) => s === v) ?? "none";

function parseStages(raw: unknown): DrmStages | null {
  if (!isRec(raw)) return null;
  return {
    io: stage(raw.io),
    time: stage(raw.time),
    frame: stage(raw.frame),
    fac: stage(raw.fac),
    sdc: stage(raw.sdc),
    msc: stage(raw.msc),
  };
}

function parseMode(raw: unknown): DrmMode | null {
  if (!isRec(raw)) return null;
  return {
    robustness: str(raw.robustness) ?? "?",
    bandwidthKhz: num(raw.bandwidth_khz),
    interleaver: str(raw.interleaver) ?? "?",
    sdcMode: str(raw.sdc_mode) ?? "?",
    mscMode: str(raw.msc_mode) ?? "?",
    protectionA: num(raw.protection_a) ?? 0,
    protectionB: num(raw.protection_b) ?? 0,
    audioServices: num(raw.audio_services) ?? 0,
    dataServices: num(raw.data_services) ?? 0,
  };
}

/** A service from the status document or an event's data; null when it is not one. */
export function parseService(raw: unknown): DrmService | null {
  if (!isRec(raw)) return null;
  const id = str(raw.id);
  if (id === null) return null;
  return {
    index: num(raw.index) ?? 1,
    id,
    label: typeof raw.label === "string" ? raw.label : "",
    audio: raw.audio !== false,
    codec: typeof raw.codec === "string" ? raw.codec : "",
    stereo: raw.stereo === true,
    bitrateKbps: num(raw.bitrate_kbps),
    selected: raw.selected === true,
    playable: raw.playable !== false,
  };
}

function parseSignal(raw: unknown): DrmSignal | null {
  if (!isRec(raw)) return null;
  return {
    snrDb: num(raw.snr_db),
    merDb: num(raw.mer_db),
    dopplerHz: num(raw.doppler_hz),
    delayMs: num(raw.delay_ms),
    wmerDb: num(raw.wmer_db),
    dcFreqHz: num(raw.dc_freq_hz),
    sampleOffsetHz: num(raw.sample_offset_hz),
  };
}

/** The `status` member of `GET /plugin-instances/{id}/status`. */
export function parseStatus(raw: unknown): DrmStatus {
  const reply = isRec(raw) ? raw : {};
  const doc: Rec = isRec(reply.status) ? reply.status : {};
  return {
    tool: parseTool(doc.tool),
    locked: doc.locked === true,
    signal: parseSignal(doc.signal),
    stages: parseStages(doc.stages),
    mode: parseMode(doc.mode),
    services: (Array.isArray(doc.services) ? doc.services : [])
      .map(parseService)
      .filter((s): s is DrmService => s !== null),
    text: str(doc.text),
    timeUtc: str(doc.time_utc),
    ifLevelDb: num(doc.if_level_db),
  };
}

export type SignalGrade = "good" | "fair" | "poor" | "none";

/**
 * How good the reception is: by the SNR in the DRM bandwidth. The 64-QAM modes need about 20 dB
 * to decode, 16-QAM about 14 dB; below 10 dB the audio breaks up whatever the mode.
 */
export function signalGrade(status: DrmStatus): SignalGrade {
  if (!status.locked) return "none";
  const snr = status.signal?.snrDb ?? null;
  if (snr === null) return "fair";
  if (snr >= 20) return "good";
  if (snr >= 12) return "fair";
  return "poor";
}

/** "10 kHz mode B, 64-QAM": the transmission in one phrase; empty when unknown. */
export function modeLabel(mode: DrmMode | null): string {
  if (mode === null) return "";
  const width = mode.bandwidthKhz === null ? "" : `${mode.bandwidthKhz} kHz `;
  return `${width}mode ${mode.robustness}, ${mode.mscMode}`;
}

/** The service the plugin plays: the selected one, else the first audio service. */
export function playingService(status: DrmStatus): DrmService | null {
  return status.services.find((s) => s.selected) ?? status.services.find((s) => s.audio) ?? null;
}

/** "AAC, stereo, 21.0 kbit/s". */
export function serviceFacts(s: DrmService): string {
  const parts: string[] = [];
  if (s.codec !== "") parts.push(s.codec);
  else parts.push(s.audio ? "audio" : "data");
  if (s.audio) parts.push(s.stereo ? "stereo" : "mono");
  if (s.bitrateKbps !== null) parts.push(`${s.bitrateKbps.toFixed(1)} kbit/s`);
  return parts.join(", ");
}

/** The station's name, or its identifier when the broadcaster sends no label. */
export const serviceName = (s: DrmService): string =>
  s.label !== "" ? s.label : `Service ${s.id}`;

/** The multiplex time as "19:30 UTC", or null. */
export function timeLabel(timeUtc: string | null): string | null {
  const m = /T(\d{2}:\d{2})$/.exec(timeUtc ?? "");
  return m === null ? null : `${m[1]} UTC`;
}

/** "33.0 dB". */
export const formatDb = (v: number | null): string => (v === null ? "—" : `${v.toFixed(1)} dB`);
