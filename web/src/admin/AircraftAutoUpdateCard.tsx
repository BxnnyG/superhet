import { useCallback, useState } from "react";
import type { AdsbApi } from "../adsb/api";
import type { AutoMode, AutoUpdate } from "../adsb/auto";
import { formatDateTime, formatRelative } from "../format";
import { describeHttpError } from "../http";
import { Alert, Badge, Select, toasts, type BadgeTone } from "../ui";
import { Card, LoadState } from "./common";
import { useLoad } from "./useLoad";

const MODE_OPTIONS = [
  { value: "off", label: "Off (only the Download button)" },
  { value: "weekly", label: "Weekly (recommended)" },
  { value: "monthly", label: "Monthly" },
];

const RESULT: Record<string, { label: string; tone: BadgeTone }> = {
  updated: { label: "Updated", tone: "success" },
  unchanged: { label: "Up to date", tone: "success" },
  failed: { label: "Failed", tone: "danger" },
};

/**
 * Keeps a downloaded aircraft database current (ADR-0035). The source rebuilds its files once a
 * week, so there is no daily option; every check is a conditional request, so an unchanged file
 * costs a few hundred bytes. A failed check leaves the installed database alone.
 */
export function AircraftAutoUpdateCard({ api }: { api: AdsbApi }) {
  const load = useCallback((s: AbortSignal) => api.autoUpdate(s), [api]);
  // The last result changes while an update runs: follow it slowly.
  const loaded = useLoad(load, 15_000);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const auto: AutoUpdate | null = loaded.data;

  const choose = async (mode: AutoMode) => {
    setBusy(true);
    setError(null);
    try {
      await api.setAutoUpdate(mode);
      toasts.push({ tone: "success", title: "Automatic update saved" });
      loaded.reload();
    } catch (e) {
      setError(describeHttpError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card
      title="Automatic update"
      description="Keeps a downloaded database current. Off until you have downloaded it once."
    >
      <div className="flex flex-col gap-3 p-4 text-sm" data-testid="aircraft-auto-update">
        <LoadState loading={loaded.loading} error={loaded.error} onRetry={loaded.reload} />
        {error !== null && <Alert tone="danger">{error}</Alert>}
        {auto !== null && (
          <>
            <Select
              label="Check for a newer database"
              value={auto.mode}
              disabled={busy}
              onChange={(v) => void choose(v as AutoMode)}
              options={MODE_OPTIONS}
              className="max-w-sm"
            />
            <p className="text-xs text-fg-muted">
              {auto.sourceCadence} A check sends one conditional request (If-None-Match) to the
              download address; if the file has not changed the server answers without sending it
              and nothing is imported. The time of each check is spread randomly, a failing source
              is retried with growing pauses (1 hour up to 1 day), and a failed update keeps the
              database you have.
              {auto.configured === null &&
                auto.eligible &&
                " Weekly is the default for a database you downloaded."}
            </p>
            {!auto.eligible && (
              <Alert tone="info">
                {auto.installed
                  ? "The installed database was imported from a file, so it is not replaced automatically. Download it once to enable updates."
                  : "No database is installed. Download it once to enable updates."}
              </Alert>
            )}
            {auto.eligible && auto.mode !== "off" && auto.nextRunMs !== null && (
              <p data-testid="aircraft-auto-next">
                Next check: <span className="font-medium">{formatDateTime(auto.nextRunMs)}</span> (
                {formatRelative(auto.nextRunMs)})
              </p>
            )}
            {auto.lastResult !== null && (
              <div className="flex flex-col gap-1" data-testid="aircraft-auto-last">
                <p className="flex flex-wrap items-center gap-2">
                  <span className="text-fg-muted">Last check:</span>
                  <Badge tone={RESULT[auto.lastResult]?.tone ?? "neutral"}>
                    {RESULT[auto.lastResult]?.label ?? auto.lastResult}
                  </Badge>
                  {auto.lastAttemptMs !== null && (
                    <span className="num text-xs text-fg-muted">
                      {formatDateTime(auto.lastAttemptMs)}
                    </span>
                  )}
                </p>
                {auto.message !== "" && <p className="text-xs text-fg-muted">{auto.message}</p>}
                {auto.lastResult === "failed" && (
                  <Alert tone="danger">
                    {auto.failures > 1 ? `${auto.failures} failed checks in a row. ` : ""}
                    The installed database was not changed.
                  </Alert>
                )}
                {auto.lastSuccessMs !== null && auto.lastResult === "failed" && (
                  <p className="text-xs text-fg-muted">
                    Last successful check: {formatDateTime(auto.lastSuccessMs)}.
                  </p>
                )}
              </div>
            )}
          </>
        )}
      </div>
    </Card>
  );
}
