import { useCallback, useState } from "react";
import { Card, LoadState, useNow } from "../admin/common";
import { useLoad } from "../admin/useLoad";
import { Badge, Select } from "../ui";
import type { SurveyApi, SurveyChannel, SurveyStatus } from "./api";
import { SINCE_PRESETS, classTone, confidenceText, formatAgo, formatMhz, sinceOf } from "./model";

function Rows({
  title,
  empty,
  channels,
  stamp,
}: {
  title: string;
  empty: string;
  channels: SurveyChannel[];
  stamp: (c: SurveyChannel) => string;
}) {
  return (
    <section className="min-w-0">
      <h3 className="border-b border-border px-4 py-2 text-xs font-semibold uppercase tracking-wide text-fg-muted">
        {title} ({channels.length})
      </h3>
      {channels.length === 0 ? (
        <p className="p-4 text-sm text-fg-muted">{empty}</p>
      ) : (
        <ul className="divide-y divide-border">
          {channels.map((c) => (
            <li key={c.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2">
              <span className="w-32 font-mono text-sm tabular-nums">{formatMhz(c.freqHz)}</span>
              <span className="min-w-0 flex-1 truncate text-sm">{c.label}</span>
              <Badge tone={classTone(c)}>{confidenceText(c.confidence)}</Badge>
              {c.confirmed && <Badge tone="success">confirmed</Badge>}
              <span className="w-36 text-right text-xs text-fg-muted">{stamp(c)}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/**
 * What changed: channels that appeared since a point in time, and channels that went quiet while
 * their hop was watched since then (silence the survey actually observed).
 */
export function ChangesCard({
  api,
  device,
  status,
}: {
  api: SurveyApi;
  device: string;
  status: SurveyStatus | null;
}) {
  const [preset, setPreset] = useState("86400");
  const now = useNow(30_000);
  const previous = status?.pass?.previousStartedMs ?? null;
  const load = useCallback(
    (signal: AbortSignal) => api.changes(device, sinceOf(preset, previous, Date.now()), signal),
    [api, device, preset, previous],
  );
  const { data, error, loading, reload } = useLoad(load, 60_000);
  return (
    <Card
      title="What changed"
      description="New transmitters, and ones that went quiet although their band was watched since."
      actions={
        <Select
          aria-label="Since"
          options={SINCE_PRESETS.map((p) =>
            p.value === "pass" && previous === null
              ? { ...p, label: "Since the last pass (about a day until one is known)" }
              : p,
          )}
          value={preset}
          onChange={setPreset}
        />
      }
    >
      <LoadState loading={loading && !data} error={error} onRetry={reload} />
      {data && (
        <div className="grid divide-y divide-border lg:grid-cols-2 lg:divide-x lg:divide-y-0">
          <Rows
            title="New"
            empty="Nothing new in this period."
            channels={data.added}
            stamp={(c) => `found ${formatAgo(c.firstSeenMs, now)}`}
          />
          <Rows
            title="Gone silent"
            empty="Nothing went quiet that was watched in this period."
            channels={data.silent}
            stamp={(c) => `last seen ${formatAgo(c.lastSeenMs, now)}`}
          />
        </div>
      )}
    </Card>
  );
}
