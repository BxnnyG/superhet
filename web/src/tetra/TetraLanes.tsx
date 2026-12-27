// The timeline: one lane per timeslot (direct mode: one lane for DM channels A and B), with who
// is on it now. Only this part follows the drawing clock.

import type { CSSProperties } from "react";
import { PlainButton, cn } from "../ui";
import type { TetraSegment, TetraStatus, TetraVoiceSelection } from "./model";
import {
  ON_GROUP_COLOR,
  SLOTS,
  SLOT_USE,
  clockDuration,
  groupColor,
  isHeld,
  laneBlocks,
  openSegment,
  partyName,
  slotCall,
  talkerOf,
} from "./monitor";
import { useServerNow } from "./useServerNow";

interface Props {
  status: TetraStatus;
  direct: boolean;
  offsetMs: number;
  /** Set while the picture must not move. */
  frozenMs: number | null;
  /** The status poll failed: nothing is claimed to be going on. */
  stale: boolean;
  windowMs: number;
  /** The selection in effect; null when the decoder does not report one. */
  selection: TetraVoiceSelection | null;
  /** Why a slot cannot be held; null when it can. */
  blocked: string | null;
  onToggle: (slot: number) => void;
}

const LANE =
  "grid grid-cols-1 gap-1 @sm/tetra:grid-cols-[11.5rem_minmax(0,1fr)] @sm/tetra:gap-2 @xl/tetra:grid-cols-[14rem_minmax(0,1fr)]";

export function TetraLanes(props: Props) {
  const { direct, windowMs } = props;
  const now = useServerNow(props.offsetMs, props.frozenMs);
  const steps = windowMs > 60_000 ? [-120, -90, -60, -30] : [-60, -45, -30, -15];
  return (
    <div data-testid="tetra-lanes">
      <ol className="flex flex-col gap-1.5 @sm/tetra:gap-1">
        {direct ? (
          <DirectLane {...props} now={now} />
        ) : (
          SLOTS.map((slot) => <SlotLane key={slot} slot={slot} {...props} now={now} />)
        )}
      </ol>
      <div className={cn(LANE, "mt-0.5")} aria-hidden="true">
        <span className="hidden @sm/tetra:block" />
        <div className="num flex justify-between text-[11px] text-fg-subtle">
          {steps.map((s) => (
            <span key={s}>{s} s</span>
          ))}
          <span>now</span>
        </div>
      </div>
    </div>
  );
}

const SpeakerIcon = () => (
  <svg
    viewBox="0 0 24 24"
    width="16"
    height="16"
    fill="none"
    stroke="currentColor"
    strokeWidth="2"
    aria-hidden="true"
  >
    <path d="M4 9v6h4l5 4V5L8 9zM16.5 9a4 4 0 0 1 0 6" />
  </svg>
);

/** Who speaks or that it is encrypted, and for how long. */
function speaking(talker: number | null, encrypted: boolean, ms: number | null): string {
  return [
    encrypted ? "Encrypted" : talker === null ? "Talker unknown" : `Radio ${talker}`,
    ms === null ? null : clockDuration(ms),
  ]
    .filter((p) => p !== null)
    .join(" · ");
}

function SlotLane({
  slot,
  status,
  stale,
  windowMs,
  selection,
  blocked,
  onToggle,
  now,
}: Props & { slot: number; now: number }) {
  const segment = stale ? null : openSegment(status, slot);
  const call = stale ? null : slotCall(status, slot);
  const use = stale
    ? null
    : (segment?.use ?? status.slots.find((s) => s.slot === slot)?.use ?? null);
  const dst = call?.dst ?? segment?.dst ?? null;
  const title =
    call !== null && dst !== null
      ? partyName(status, dst, call.callType)
      : use === null
        ? "No information"
        : (SLOT_USE[use] ?? use);
  const held = selection !== null && isHeld(selection, slot);
  const heard = !stale && status.audio?.silent === null && status.audio.slot === slot;
  const detail =
    call !== null
      ? speaking(
          talkerOf(call),
          call.encrypted,
          call.startedMs === null ? null : now - call.startedMs,
        )
      : use === "traffic"
        ? "Caller not known"
        : held
          ? "Waiting"
          : null;
  return (
    <li className={LANE} data-testid={`tetra-slot-${slot}`}>
      <PlainButton
        aria-pressed={held}
        disabled={blocked !== null}
        title={
          blocked ??
          (held
            ? `Timeslot ${slot} is held. Click to follow the calls again.`
            : `Hold timeslot ${slot}: hear only what is on it`)
        }
        onClick={() => onToggle(slot)}
        className={cn(
          "grid h-11 min-w-0 grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-2 rounded-md border px-2 text-left",
          held || heard ? "border-accent bg-accent-soft" : "border-border bg-surface-1",
          blocked === null && "hover:border-border-strong",
          "disabled:cursor-default",
        )}
      >
        <span className="font-mono text-xs font-semibold text-fg-muted" title="Timeslot">
          TS{slot}
        </span>
        <span className="min-w-0">
          <span className="block truncate text-sm font-medium text-fg">
            {call !== null && dst !== null && <Dot ssi={dst} />}
            {title}
          </span>
          {(held || detail !== null) && (
            <span className="num block truncate text-xs text-fg-muted">
              {[held ? "Held" : null, detail].filter((p) => p !== null).join(" · ")}
            </span>
          )}
        </span>
        {heard && (
          <span className="text-accent">
            <SpeakerIcon />
            <span className="sr-only">You hear this timeslot</span>
          </span>
        )}
      </PlainButton>
      <Track
        status={status}
        label={`Timeslot ${slot}`}
        segments={status.timeline.filter((s) => s.slot === slot && s.channel === null)}
        now={now}
        windowMs={windowMs}
      />
    </li>
  );
}

function DirectLane({ status, stale, windowMs, now }: Props & { now: number }) {
  const segments = status.timeline.filter((s) => s.channel !== null);
  const call = stale ? null : (status.now.find((c) => c.dmo !== null) ?? null);
  const active = stale ? null : (call?.dmoChannel ?? status.signal.channel);
  return (
    <li className={LANE} data-testid="tetra-dm-lane">
      <div className="flex h-11 min-w-0 items-center gap-2 rounded-md border border-border bg-surface-1 px-2">
        <span className="flex gap-1" role="group" aria-label="Direct mode channel">
          {["A", "B"].map((ch) => (
            <span
              key={ch}
              aria-current={active === ch ? "true" : undefined}
              title={`DM channel ${ch}${active === ch ? ", in use" : ""}`}
              className={cn(
                "rounded px-1.5 py-0.5 font-mono text-xs font-semibold",
                active === ch ? "bg-accent text-accent-fg" : "bg-surface-2 text-fg-muted",
              )}
            >
              {ch}
            </span>
          ))}
        </span>
        <span className="min-w-0">
          <span className="block truncate text-sm font-medium text-fg">
            {call === null ? (
              "Nobody transmits"
            ) : (
              <>
                {call.dst !== null && <Dot ssi={call.dst} />}
                {call.dst === null ? "Call" : partyName(status, call.dst, call.callType)}
              </>
            )}
          </span>
          <span className="num block truncate text-xs text-fg-muted">
            {call === null
              ? "Direct mode"
              : speaking(
                  talkerOf(call),
                  call.encrypted,
                  call.startedMs === null ? null : now - call.startedMs,
                )}
          </span>
        </span>
      </div>
      <Track
        status={status}
        label="Direct mode"
        segments={segments}
        now={now}
        windowMs={windowMs}
      />
    </li>
  );
}

const Dot = ({ ssi }: { ssi: number }) => (
  <span
    aria-hidden="true"
    className="mr-1.5 inline-block size-2 rounded-full align-middle"
    style={{ background: groupColor(ssi) }}
  />
);

const HATCH =
  "repeating-linear-gradient(135deg, var(--warn) 0 6px, color-mix(in srgb, var(--warn) 45%, var(--surface-1)) 6px 11px)";

function blockText(status: TetraStatus, s: TetraSegment, seconds: number): string {
  return [
    s.channel === null ? null : `Channel ${s.channel}`,
    s.dst === null ? (SLOT_USE[s.use] ?? s.use) : partyName(status, s.dst),
    s.talker === null ? null : `radio ${s.talker}`,
    s.encrypted === true ? "encrypted" : null,
    `${Math.round(seconds)} s`,
  ]
    .filter((p) => p !== null)
    .join(" · ");
}

function Track({
  status,
  label,
  segments,
  now,
  windowMs,
}: {
  status: TetraStatus;
  label: string;
  segments: TetraSegment[];
  now: number;
  windowMs: number;
}) {
  const blocks = laneBlocks(segments, now, windowMs);
  // Both DM channels in the window: A above, B below.
  const split = new Set(blocks.map((b) => b.segment.channel)).size > 1;
  return (
    <ul
      aria-label={`${label}, last ${windowMs / 1000} seconds`}
      className="relative h-6 min-w-0 overflow-hidden rounded-md bg-surface-2 @sm/tetra:h-11"
      style={{
        backgroundImage:
          "repeating-linear-gradient(90deg, transparent 0 calc(25% - 1px), var(--border) calc(25% - 1px) 25%)",
      }}
    >
      {blocks.map(({ segment: s, left, width, open }) => {
        // A block of talk is traffic; the rest is a thin mark.
        const talk = s.use === "traffic";
        const text = blockText(status, s, (width / 100) * (windowMs / 1000));
        const style: CSSProperties = { left: `${left}%`, width: `${width}%` };
        if (talk && s.encrypted === true) style.background = HATCH;
        else if (talk && s.dst !== null) {
          style.background = groupColor(s.dst);
          style.color = ON_GROUP_COLOR;
        }
        if (split) {
          style.top = s.channel === "B" ? "52%" : "8%";
          style.bottom = s.channel === "B" ? "8%" : "52%";
        }
        return (
          <li
            key={`${s.channel ?? ""}${s.fromMs}`}
            data-testid="tetra-block"
            data-use={s.use}
            data-encrypted={s.encrypted === true || undefined}
            title={text}
            aria-label={text}
            style={style}
            className={cn(
              "@container/block absolute flex items-center overflow-hidden text-xs font-medium whitespace-nowrap",
              !split &&
                (talk
                  ? "top-0.5 bottom-0.5 @sm/tetra:top-2 @sm/tetra:bottom-2"
                  : "top-2.5 bottom-2.5 @sm/tetra:top-4.5 @sm/tetra:bottom-4.5"),
              talk ? "rounded" : "rounded-sm bg-border-strong",
              talk && s.dst === null && s.encrypted !== true && "bg-fg-subtle text-surface-1",
              open && talk && "rounded-r-none",
            )}
          >
            {talk && (
              <span
                aria-hidden="true"
                // Only where it fits whole; the colour, the hatching and the tooltip remain.
                className={cn(
                  "hidden px-1.5",
                  s.encrypted === true
                    ? // Readable on the hatching.
                      "mx-1 rounded-sm bg-surface-1 px-1 text-fg @min-[5.5rem]/block:inline"
                    : "@min-[3.5rem]/block:inline",
                )}
              >
                {s.encrypted === true ? "encrypted" : (s.dst ?? "in use")}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
