import { Facts } from "../broadcast/Facts";
import { Alert, Badge, cn } from "../ui";
import {
  formatDb,
  modeLabel,
  playingService,
  serviceFacts,
  serviceName,
  signalGrade,
  timeLabel,
  type DrmStages,
  type DrmStatus,
  type SignalGrade,
  type StageState,
} from "./model";

interface Props {
  status: DrmStatus;
  /** The status poll failed lately: do not claim a station is still on. */
  stale: boolean;
  /** The decoder is running and gets input; false shows "waiting" instead of "searching". */
  running: boolean;
}

const GRADE_TONE: Record<SignalGrade, "success" | "warn" | "danger" | "neutral"> = {
  good: "success",
  fair: "warn",
  poor: "danger",
  none: "neutral",
};
const GRADE_LABEL: Record<SignalGrade, string> = {
  good: "Good signal",
  fair: "Fair signal",
  poor: "Weak signal",
  none: "No DRM signal",
};
const STAGE_TONE: Record<StageState, "success" | "warn" | "danger" | "neutral"> = {
  ok: "success",
  crc: "danger",
  error: "danger",
  none: "neutral",
};
const STAGE_TITLE: Record<keyof DrmStages, string> = {
  io: "Input from the receiver",
  time: "Time synchronisation",
  frame: "Frame synchronisation",
  fac: "Fast access channel: the mode and the service list",
  sdc: "Service description channel: labels and coding",
  msc: "Main service channel: the audio itself",
};

const STAGE_LABEL: Record<keyof DrmStages, string> = {
  io: "IO",
  time: "Time",
  frame: "Frame",
  fac: "FAC",
  sdc: "SDC",
  msc: "MSC",
};

/** The explanation shown while Dream is not installed (or too old to run headless). */
export function NeedsDream({ status }: { status: DrmStatus }) {
  const { tool } = status;
  const old = tool.state === "unsupported";
  return (
    <div data-testid="drm-needs-tool">
      <Alert tone="warn">
        <p className="font-medium">{old ? "Dream is too old" : "Needs Dream"}</p>
        <p className="mt-1">
          {tool.message ??
            (old
              ? "This Dream has no headless status interface; Dream 2.4 or newer is needed."
              : "Dream is not installed. The Superhet image ships it; other installs need Dream 2.4 or newer.")}
        </p>
        <p className="mt-1">
          Put <code>dream</code> on the plugin host&apos;s <code>PATH</code> or point{" "}
          <code>SUPERHET_DREAM_PATH</code> at it, then restart this decoder. Install steps and the
          limits are in <code>docs/plugins-drm.md</code>.
        </p>
        {tool.detail !== null && <p className="mt-1 text-xs break-words">{tool.detail}</p>}
        {tool.searched.length > 0 && (
          <p className="mt-1 text-xs break-words">Looked for: {tool.searched.join("; ")}</p>
        )}
      </Alert>
    </div>
  );
}

/**
 * "Now receiving" for DRM: the station and what it sends (codec, bit rate, text message), the
 * transmission mode and the signal quality; while Dream is missing it explains what to install.
 */
export function DrmNow({ status, stale, running }: Props) {
  if (!stale && (status.tool.state === "missing" || status.tool.state === "unsupported")) {
    return <NeedsDream status={status} />;
  }
  if (!stale && status.tool.state === "failed") {
    return (
      <div data-testid="drm-tool-failed">
        <Alert tone="danger">
          <p className="font-medium">Dream could not be started</p>
          <p className="mt-1 text-xs break-words">{status.tool.detail ?? status.tool.path}</p>
        </Alert>
      </div>
    );
  }
  const locked = !stale && status.locked;
  const grade = stale ? "none" : signalGrade(status);
  const playing = locked ? playingService(status) : null;
  const others = locked ? status.services.filter((s) => s !== playing) : [];
  const time = locked ? timeLabel(status.timeUtc) : null;
  return (
    <div
      data-testid="drm-now"
      className={cn(
        "flex flex-col gap-1.5 border-t border-border px-3 py-2 text-sm",
        locked && "bg-success-soft/40",
      )}
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <Badge tone={GRADE_TONE[grade]} dot pulse={locked}>
          {stale
            ? "Status unavailable"
            : locked
              ? GRADE_LABEL[grade]
              : running
                ? "Searching for a DRM signal"
                : "Waiting for the decoder"}
        </Badge>
        {locked && status.mode !== null && (
          <Badge tone="neutral" title="Transmission mode from the FAC and SDC">
            {modeLabel(status.mode)}
          </Badge>
        )}
        {locked && status.signal !== null && (
          <span className="num text-xs text-fg-muted" data-testid="drm-quality">
            SNR {formatDb(status.signal.snrDb)} · MER {formatDb(status.signal.merDb)}
          </span>
        )}
        {time !== null && <span className="num text-xs text-fg-subtle">{time}</span>}
        {!stale && (locked || running) && status.stages !== null && (
          <Stages stages={status.stages} />
        )}
      </div>
      {playing !== null && (
        <div className="flex flex-col gap-0.5" data-testid="drm-station">
          <div className="flex flex-wrap items-baseline gap-x-3">
            <span className="text-base font-semibold text-fg" data-testid="drm-station-name">
              {serviceName(playing)}
            </span>
            <span className="num text-xs text-fg-muted">{serviceFacts(playing)}</span>
          </div>
          {!playing.playable && (
            <p className="text-xs text-warn" data-testid="drm-unplayable">
              This station sends {playing.codec}, which this Dream cannot decode (it needs a build
              with fdk-aac); there is no audio.
            </p>
          )}
          {playing.playable && playing.audio && status.tool.aac === "missing" && (
            <p className="text-xs text-warn" data-testid="drm-no-aac">
              The FAAD2 DRM library (<code>libfaad_drm</code>) is missing, so AAC services cannot be
              played.
            </p>
          )}
          {status.text !== null && (
            <p className="break-words text-fg-muted" data-testid="drm-text">
              {status.text}
            </p>
          )}
        </div>
      )}
      {others.length > 0 && (
        <ul
          className="flex flex-wrap gap-x-4 gap-y-0.5 text-xs text-fg-muted"
          aria-label="Other services"
        >
          {others.map((s) => (
            <li key={s.index} data-testid="drm-other-service">
              <span className="text-fg">{serviceName(s)}</span> · {serviceFacts(s)}
            </li>
          ))}
        </ul>
      )}
      {locked && <Details status={status} />}
    </div>
  );
}

const unit = (v: number | null, u: string, digits = 2): string | null =>
  v === null ? null : `${v.toFixed(digits)} ${u}`;

/** Everything Dream reports about the transmission and the reception. */
function Details({ status }: { status: DrmStatus }) {
  const { signal: s, mode: m, ifLevelDb } = status;
  return (
    <details className="text-xs" data-testid="drm-details">
      <summary className="focus-ring cursor-pointer text-fg-muted">Transmission details</summary>
      <div className="grid gap-x-6 gap-y-2 pt-1 sm:grid-cols-2">
        {s && (
          <Facts
            rows={[
              ["SNR", unit(s.snrDb, "dB", 1)],
              ["MER (MSC cells)", unit(s.merDb, "dB", 1)],
              ["WMER (MSC)", unit(s.wmerDb, "dB", 1)],
              ["Doppler", unit(s.dopplerHz, "Hz")],
              ["Delay spread", unit(s.delayMs, "ms")],
              ["IF level", unit(ifLevelDb, "dB", 1)],
              ["DC carrier at", unit(s.dcFreqHz, "Hz", 0)],
              ["Sample rate offset", unit(s.sampleOffsetHz, "Hz")],
            ]}
          />
        )}
        {m && (
          <Facts
            rows={[
              ["Robustness mode", m.robustness],
              ["Bandwidth", m.bandwidthKhz === null ? null : `${m.bandwidthKhz} kHz`],
              ["MSC modulation", m.mscMode],
              ["SDC modulation", m.sdcMode],
              ["Interleaver", m.interleaver],
              ["Protection A / B", `${m.protectionA} / ${m.protectionB}`],
              ["Audio services", String(m.audioServices)],
              ["Data services", String(m.dataServices)],
              ["Multiplex time", status.timeUtc?.replace("T", " ")],
            ]}
          />
        )}
      </div>
    </details>
  );
}

function Stages({ stages }: { stages: DrmStages }) {
  return (
    <span className="flex flex-wrap gap-1" role="group" aria-label="Receiver stages">
      {(["io", "time", "frame", "fac", "sdc", "msc"] as const).map((key) => (
        <Badge
          key={key}
          tone={STAGE_TONE[stages[key]]}
          title={`${STAGE_TITLE[key]}: ${stages[key]}`}
        >
          {STAGE_LABEL[key]}
        </Badge>
      ))}
    </span>
  );
}
