// The sensor dashboard of the rtl_433 decoder: one card per sensor with its current values, and
// for the chosen one the history of every quantity and how it was received.

import { useMemo, useState } from "react";
import { ago } from "../digital/ago";
import { formatTime, type DecoderEvent } from "../decoders/events";
import { Badge, PlainButton, cn } from "../ui";
import { SENSOR_STALE_MS, sensors, type Quantity, type Sensor } from "./model";

const name = (s: Sensor): string => (s.id === null ? s.model : `${s.model} #${s.id}`);

export function SensorView({ events, nowMs }: { events: readonly DecoderEvent[]; nowMs: number }) {
  const list = useMemo(() => sensors(events, nowMs), [events, nowMs]);
  const [picked, setPicked] = useState<string | null>(null);
  const chosen = list.find((s) => s.key === picked) ?? null;
  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-3" data-testid="sensor-view">
      {chosen !== null && <SensorDetails s={chosen} />}
      {list.length === 0 && (
        <p role="status" className="py-2 text-sm text-fg-muted">
          No sensor heard in the last 7 days. Older readings are in the log.
        </p>
      )}
      <ul
        aria-label="Sensors"
        className="grid grid-cols-[repeat(auto-fill,minmax(14rem,1fr))] gap-2 pt-1"
      >
        {list.map((s) => (
          <li key={s.key}>
            <PlainButton
              aria-pressed={s.key === picked}
              onClick={() => setPicked(s.key === picked ? null : s.key)}
              className={cn(
                "focus-ring flex h-full w-full flex-col gap-1 rounded-lg border border-border bg-surface-2 px-3 py-2 text-left hover:border-accent",
                s.key === picked && "border-accent bg-accent-soft",
                nowMs - s.lastSeenMs > SENSOR_STALE_MS && "opacity-50",
              )}
            >
              <span className="flex items-center gap-1.5">
                <span className="min-w-0 truncate text-sm font-medium text-fg" title={name(s)}>
                  {name(s)}
                </span>
                {s.channel !== null && <Badge tone="neutral">ch {s.channel}</Badge>}
                {s.battery?.low === true && (
                  <span className="shrink-0 whitespace-nowrap">
                    <Badge tone="warn">battery low</Badge>
                  </span>
                )}
              </span>
              <span className="flex flex-wrap gap-x-3 gap-y-0.5">
                {s.quantities.map((q) => (
                  <span key={q.key} className="flex items-baseline gap-1">
                    <span className="text-[11px] text-fg-subtle">{q.label}</span>
                    <span className="num text-base font-semibold text-fg">{q.text}</span>
                  </span>
                ))}
                {s.quantities.length === 0 && (
                  <span className="text-xs text-fg-subtle">no measured values</span>
                )}
              </span>
              <span className="mt-auto text-xs text-fg-subtle">
                {ago(s.lastSeenMs, nowMs)} · {s.readings} reading{s.readings === 1 ? "" : "s"}
              </span>
            </PlainButton>
          </li>
        ))}
      </ul>
    </div>
  );
}

function SensorDetails({ s }: { s: Sensor }) {
  const facts: [string, string | null][] = [
    ["Battery", s.battery?.text ?? null],
    ["RSSI", s.rssi === null ? null : `${s.rssi.toFixed(1)} dB`],
    ["SNR", s.snr === null ? null : `${s.snr.toFixed(1)} dB`],
    ["Noise", s.noise === null ? null : `${s.noise.toFixed(1)} dB`],
    ["Frequency", s.freqMhz === null ? null : `${s.freqMhz.toFixed(3)} MHz`],
    ["Modulation", s.modulation],
    ["Protocol", s.protocol === null ? null : String(s.protocol)],
  ];
  return (
    <section
      aria-label={`Details of ${name(s)}`}
      className="mt-1 mb-2 rounded-lg border border-border bg-surface-1 px-3 py-2"
    >
      <h3 className="text-sm font-semibold text-fg">{name(s)}</h3>
      <dl className="mt-1 flex flex-wrap gap-x-4 text-xs">
        {facts.map(([k, v]) =>
          v === null ? null : (
            <div key={k} className="flex gap-1">
              <dt className="text-fg-subtle">{k}</dt>
              <dd className="num text-fg">{v}</dd>
            </div>
          ),
        )}
      </dl>
      <div className="mt-2 grid grid-cols-[repeat(auto-fill,minmax(14rem,1fr))] gap-3">
        {s.quantities.map((q) => (
          <Chart key={q.key} q={q} />
        ))}
      </div>
    </section>
  );
}

const W = 200;
const H = 40;

function Chart({ q }: { q: Quantity }) {
  const first = q.history[0];
  if (first === undefined) return null;
  const values = q.history.map((p) => p.value);
  const min = Math.min(...values);
  const max = Math.max(...values);
  const span = q.latest.tsMs - first.tsMs;
  const x = (t: number) => (span === 0 ? W / 2 : ((t - first.tsMs) / span) * W);
  const y = (v: number) => (max === min ? H / 2 : H - 2 - ((v - min) / (max - min)) * (H - 4));
  const line = q.history.map((p) => `${x(p.tsMs).toFixed(1)},${y(p.value).toFixed(1)}`).join(" ");
  return (
    <figure className="min-w-0">
      <figcaption className="flex justify-between gap-2 text-xs">
        <span className="text-fg-muted">{q.label}</span>
        <span className="num text-fg-subtle">
          {min} – {max}
        </span>
      </figcaption>
      <svg
        role="img"
        aria-label={`${q.label} history, ${q.history.length} readings`}
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        className="h-10 w-full text-accent"
      >
        {q.history.length > 1 ? (
          <polyline
            points={line}
            fill="none"
            stroke="currentColor"
            strokeWidth={1.5}
            vectorEffect="non-scaling-stroke"
          />
        ) : (
          <circle cx={W / 2} cy={H / 2} r={2} fill="currentColor" />
        )}
      </svg>
      <p className="num flex justify-between text-[11px] text-fg-subtle">
        <span>{formatTime(first.tsMs)}</span>
        <span>{formatTime(q.latest.tsMs)}</span>
      </p>
    </figure>
  );
}
