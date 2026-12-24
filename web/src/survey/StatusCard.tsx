import { useCallback, useState } from "react";
import { Card, LoadState, useNow } from "../admin/common";
import { useLoad } from "../admin/useLoad";
import { Badge, Button, PauseIcon, PlayIcon } from "../ui";
import type { SurveyApi, SurveyHop, SurveyStatus } from "./api";
import {
  discoveryProgress,
  passProgress,
  passText,
  formatAgo,
  formatMhz,
  formatSpan,
  observedTotal,
  statusLine,
  summariseHops,
} from "./model";

function Progress({ value, label }: { value: number; label: string }) {
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(value * 100)}
      className="h-2 w-full overflow-hidden rounded-full bg-surface-2"
    >
      <div
        className="h-full rounded-full bg-accent transition-all"
        style={{ width: `${Math.round(value * 100)}%` }}
      />
    </div>
  );
}

function tone(s: SurveyStatus | null): "success" | "warn" | "neutral" | "danger" {
  if (s === null) return "danger";
  return s.state === "running" ? "success" : s.state === "waiting" ? "warn" : "neutral";
}

const HOPS_SHOWN = 40;

function HopsTable({ hops, estimate }: { hops: SurveyHop[]; estimate: number | null }) {
  const [all, setAll] = useState(false);
  const now = useNow(30_000);
  const sum = summariseHops(hops);
  const shown = all ? hops : hops.slice(0, HOPS_SHOWN);
  return (
    <div className="border-t border-border">
      <p className="px-4 py-3 text-sm text-fg-muted">
        {sum.hops} hops seen, {sum.neverWatched} not yet watched with the long dwell,{" "}
        {formatSpan(sum.watchedS)} of long watching in total
        {estimate !== null && <>; one full round takes about {formatSpan(estimate)}</>}.
      </p>
      <div className="overflow-x-auto">
        <table className="w-full min-w-[34rem] text-left text-sm">
          <thead className="text-xs uppercase tracking-wide text-fg-muted">
            <tr>
              <th className="px-4 py-2 font-medium">Hop</th>
              <th className="px-2 py-2 font-medium">Observed in total</th>
              <th className="px-2 py-2 font-medium">Long looks</th>
              <th className="px-2 py-2 font-medium">Last watched</th>
              <th className="px-4 py-2 text-right font-medium">Signals</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border">
            {shown.map((h) => (
              <tr key={h.centerHz}>
                <td className="px-4 py-2 font-mono tabular-nums">
                  {formatMhz(h.loHz)} - {formatMhz(h.hiHz)}
                </td>
                <td className="px-2 py-2 tabular-nums">{formatSpan(observedTotal(h))}</td>
                <td className="px-2 py-2 tabular-nums">{h.passes}</td>
                <td className="px-2 py-2 text-fg-muted">{formatAgo(h.lastWatchedMs, now)}</td>
                <td className="px-4 py-2 text-right tabular-nums">{h.detections}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {hops.length > HOPS_SHOWN && (
        <div className="p-3">
          <Button size="sm" onClick={() => setAll((a) => !a)}>
            {all ? "Show fewer" : `Show all ${hops.length} hops`}
          </Button>
        </div>
      )}
    </div>
  );
}

/** Progress of the current survey, how long each hop was observed and the cycle estimate. */
export function StatusCard({
  api,
  device,
  status,
  online,
  busy,
  onStart,
  onStop,
}: {
  api: SurveyApi;
  device: string;
  status: SurveyStatus | null;
  online: boolean;
  busy: boolean;
  onStart: () => void;
  onStop: () => void;
}) {
  const load = useCallback((signal: AbortSignal) => api.hops(device, signal), [api, device]);
  const hops = useLoad(load, 30_000);
  const running = status !== null && status.state !== "off";
  return (
    <Card
      title="Survey"
      actions={
        running ? (
          <Button size="sm" icon={<PauseIcon size={14} />} disabled={busy} onClick={onStop}>
            Stop
          </Button>
        ) : (
          <Button
            size="sm"
            variant="primary"
            icon={<PlayIcon size={14} />}
            disabled={busy || !online}
            onClick={onStart}
          >
            Start
          </Button>
        )
      }
    >
      <div className="grid gap-3 p-4">
        <div className="flex flex-wrap items-center gap-2">
          <Badge tone={tone(status)} dot pulse={status?.state === "running"}>
            {status === null
              ? "Offline"
              : status.state === "off"
                ? "Off"
                : status.state === "running"
                  ? "Running"
                  : "Waiting"}
          </Badge>
          <span className="text-sm">{statusLine(status)}</span>
        </div>
        {status !== null && status.state !== "off" && (
          <>
            {status.pass ? (
              <>
                <p className="text-sm">{passText(status.pass)}</p>
                <Progress
                  value={passProgress(status.pass)}
                  label={
                    status.pass.kind === "discovery" ? "Discovery sweep progress" : "Round progress"
                  }
                />
              </>
            ) : (
              status.phase === "discovery" && (
                <Progress value={discoveryProgress(status)} label="Discovery sweep progress" />
              )
            )}
            {status.probe && (
              <p className="text-sm">
                Checking {formatMhz(status.probe.freqHz)} with {status.probe.tool} (
                {formatSpan(status.probe.elapsedS)})
              </p>
            )}
            {status.hop && (
              <>
                <p className="text-sm text-fg-muted">
                  Hop {status.hop.index + 1} of {status.hops}: {formatMhz(status.hop.loHz)} -{" "}
                  {formatMhz(status.hop.hiHz)}, {formatSpan(status.hop.elapsedS)} of{" "}
                  {formatSpan(status.hop.dwellS)}
                </p>
                <Progress
                  value={
                    status.hop.dwellS === 0
                      ? 0
                      : Math.min(1, status.hop.elapsedS / status.hop.dwellS)
                  }
                  label="Dwell progress"
                />
              </>
            )}
            <dl className="grid grid-cols-2 gap-3 text-sm sm:grid-cols-3">
              <div>
                <dt className="text-xs text-fg-muted">Discovery sweep</dt>
                <dd>about {formatSpan(status.discoveryEstimateS)}</dd>
              </div>
              <div>
                <dt className="text-xs text-fg-muted">One long-dwell round</dt>
                <dd>about {formatSpan(status.cycleEstimateS)}</dd>
              </div>
              <div>
                <dt className="text-xs text-fg-muted">Device sharing</dt>
                <dd>{status.mode === "dedicated" ? "Dedicated" : "Only when idle"}</dd>
              </div>
            </dl>
          </>
        )}
      </div>
      <LoadState loading={hops.loading && !hops.data} error={hops.error} onRetry={hops.reload} />
      {hops.data && hops.data.length > 0 && (
        <HopsTable
          hops={hops.data}
          estimate={status && status.state !== "off" ? status.cycleEstimateS : null}
        />
      )}
    </Card>
  );
}
