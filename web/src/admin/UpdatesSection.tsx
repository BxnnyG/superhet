import { useCallback, useEffect, useMemo, useState } from "react";
import { formatDateTime, formatRelative } from "../format";
import { HttpError, describeHttpError } from "../http";
import {
  Alert,
  Badge,
  Button,
  ConfirmDialog,
  CopyIcon,
  DownloadIcon,
  MarkdownLite,
  RefreshIcon,
  Select,
  Toggle,
  toasts,
} from "../ui";
import { Card, LoadState, SectionHeader } from "./common";
import {
  createUpdatesApi,
  sameVersion,
  type ReleaseNote,
  type UpdateChannel,
  type UpdatesApi,
  type UpdatesInfo,
} from "./updatesApi";
import { useLoad } from "./useLoad";
import { publishAvailableUpdate } from "../shell/useVersion";
import { useUpdateProgress, type UpdateProgress } from "./useUpdateProgress";

const CHANNELS = [
  { value: "auto", label: "Automatic (follow this installation)" },
  { value: "stable", label: "Stable releases only" },
  { value: "prerelease", label: "Pre-releases included" },
];

const STARTING: UpdateProgress = { phase: "running", job: null, running: null };

const STEPS = [
  { id: "check", label: "Check" },
  { id: "download", label: "Download" },
  { id: "pull", label: "Pull images" },
  { id: "apply", label: "Restart" },
];

/** The web bundle's own version (set by the image build; empty for a local build). */
const WEB_VERSION: string = import.meta.env.VITE_SUPERHET_VERSION ?? "";

/**
 * About and updates (ADR-0037): what this installation runs, whether a newer release exists, and
 * the update itself through the optional updater service (or the shell commands without it).
 */
export function UpdatesSection({ api: injected }: { api?: UpdatesApi }) {
  const api = useMemo(() => injected ?? createUpdatesApi(), [injected]);
  const load = useCallback((s: AbortSignal) => api.get(s), [api]);
  const loaded = useLoad(load);
  const [info, setInfo] = useState<UpdatesInfo | null>(null);
  // The latest answer wins: the initial load, then every action's reply.
  const shown = info ?? loaded.data;
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<"update" | "no-backup" | null>(null);
  const [target, setTarget] = useState<string | null>(null);

  // A page reload in the middle of an update picks the running job up again.
  useEffect(() => {
    const ctrl = new AbortController();
    api.job(ctrl.signal).then(
      (job) => {
        if (job?.state === "running") setTarget(job.version);
      },
      () => undefined,
    );
    return () => ctrl.abort();
  }, [api]);

  const progress = useUpdateProgress(api, target);

  // Keep the "Update" badges of the menus in step with what this page knows.
  useEffect(() => {
    if (shown !== null) publishAvailableUpdate(shown.updateAvailable ? shown.latest : null);
  }, [shown]);

  const run = async (action: () => Promise<UpdatesInfo>, done?: string) => {
    setBusy(true);
    setError(null);
    try {
      setInfo(await action());
      if (done) toasts.push({ tone: "success", title: done });
    } catch (e) {
      setError(describeHttpError(e));
    } finally {
      setBusy(false);
    }
  };

  const start = async (version: string, skipBackup: boolean) => {
    setConfirm(null);
    setBusy(true);
    setError(null);
    try {
      await api.apply(version, skipBackup);
      setTarget(version);
    } catch (e) {
      if (e instanceof HttpError && e.code === "backup_failed") {
        setError(e.message);
        setConfirm("no-backup");
      } else {
        setError(describeHttpError(e));
      }
    } finally {
      setBusy(false);
    }
  };

  const latest: ReleaseNote | null = shown?.newer[0] ?? null;

  return (
    <div className="flex flex-col gap-5" data-testid="updates-section">
      <SectionHeader
        title="About and updates"
        description="The version this installation runs, and whether a newer release is available."
      />
      <LoadState loading={loaded.loading} error={loaded.error} onRetry={loaded.reload} />
      {error !== null && <Alert tone="danger">{error}</Alert>}
      {shown !== null && (
        <>
          <AboutCard info={shown} />
          {target !== null ? (
            <ProgressCard
              target={target}
              progress={progress ?? STARTING}
              onClose={() => setTarget(null)}
            />
          ) : (
            <>
              {shown.updateAvailable && latest !== null && (
                <AvailableCard
                  info={shown}
                  latest={latest}
                  busy={busy}
                  onUpdate={() => setConfirm("update")}
                />
              )}
              <CheckCard
                info={shown}
                busy={busy}
                onSave={(patch) => void run(() => api.saveSettings(patch), "Update settings saved")}
                onCheck={() => void run(() => api.checkNow())}
              />
            </>
          )}
        </>
      )}
      {confirm === "update" && latest !== null && (
        <ConfirmDialog
          title={`Update to ${latest.version}?`}
          confirmLabel="Back up and update"
          busy={busy}
          onConfirm={() => void start(latest.version, false)}
          onCancel={() => setConfirm(null)}
        >
          <p>
            A backup of the settings and accounts is written first. Then the new images are
            downloaded and the services restart; the receiver is unavailable for a minute or two and
            this page reconnects by itself.
          </p>
        </ConfirmDialog>
      )}
      {confirm === "no-backup" && latest !== null && (
        <ConfirmDialog
          title="Update without a backup?"
          confirmLabel="Update anyway"
          confirmVariant="danger"
          busy={busy}
          onConfirm={() => void start(latest.version, true)}
          onCancel={() => setConfirm(null)}
        >
          <p>
            The backup before the update failed. If you continue there is no fresh backup to go back
            to. Cancel and fix the backup (Backup section) to be safe.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function AboutCard({ info }: { info: UpdatesInfo }) {
  const { build } = info;
  const kindLabel =
    build.kind === "release"
      ? "Release"
      : build.kind === "edge"
        ? "Development build of main"
        : "Local build";
  const webDiffers = WEB_VERSION !== "" && !sameVersion(WEB_VERSION, build.version);
  return (
    <Card title="This installation">
      <dl className="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-2 p-4 text-sm">
        <dt className="text-fg-muted">Version</dt>
        <dd className="flex flex-wrap items-center gap-2">
          <span className="num font-medium" data-testid="about-version">
            {build.version}
          </span>
          <Badge tone={build.kind === "release" ? "success" : "neutral"}>{kindLabel}</Badge>
        </dd>
        <dt className="text-fg-muted">Revision</dt>
        <dd className="num font-mono" title={build.gitSha} data-testid="about-sha">
          {build.gitSha === "unknown" ? "unknown" : build.gitSha.slice(0, 12)}
        </dd>
        <dt className="text-fg-muted">Built</dt>
        <dd className="num">{build.buildDate}</dd>
        <dt className="text-fg-muted">Update channel</dt>
        <dd>{info.check.channel === "stable" ? "Stable" : "Pre-releases included"}</dd>
        {build.kind === "release" && build.releaseUrl !== "" && (
          <>
            <dt className="text-fg-muted">Release notes</dt>
            <dd>
              <a
                href={build.releaseUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="text-accent hover:underline"
              >
                {build.version} on GitHub
              </a>
            </dd>
          </>
        )}
      </dl>
      {webDiffers && (
        <div className="px-4 pb-4">
          <Alert tone="warn">
            This page was loaded from version {WEB_VERSION}, the server runs {build.version}. Reload
            the page to use the new interface.
          </Alert>
        </div>
      )}
    </Card>
  );
}

function AvailableCard({
  info,
  latest,
  busy,
  onUpdate,
}: {
  info: UpdatesInfo;
  latest: ReleaseNote;
  busy: boolean;
  onUpdate: () => void;
}) {
  const { updater } = info;
  const canApply = updater.reachable && !updater.busy;
  const older = info.newer.slice(1);
  return (
    <Card
      title={`Update available: ${latest.version}`}
      description={
        latest.publishedAt !== "" ? `Published ${latest.publishedAt.slice(0, 10)}` : undefined
      }
      actions={
        canApply ? (
          <Button variant="primary" icon={<DownloadIcon />} onClick={onUpdate} disabled={busy}>
            Update to {latest.version}
          </Button>
        ) : undefined
      }
    >
      <div className="flex flex-col gap-4 p-4 text-sm" data-testid="update-available">
        {latest.prerelease && <Badge tone="warn">Pre-release</Badge>}
        {latest.body.trim() !== "" ? (
          <MarkdownLite text={latest.body} className="text-fg-muted" />
        ) : (
          <p className="text-fg-muted">No release notes were published.</p>
        )}
        {older.length > 0 && (
          <details>
            <summary className="cursor-pointer text-fg-muted">
              {older.length} more release{older.length === 1 ? "" : "s"} since your version
            </summary>
            <div className="mt-2 flex flex-col gap-3">
              {older.map((r) => (
                <div key={r.tag} className="rounded-md border border-border p-3">
                  <p className="mb-1 font-medium">{r.version}</p>
                  <MarkdownLite text={r.body} className="text-fg-muted" />
                </div>
              ))}
            </div>
          </details>
        )}
        {!canApply && <ManualUpdate info={info} />}
      </div>
    </Card>
  );
}

function ManualUpdate({ info }: { info: UpdatesInfo }) {
  const { updater } = info;
  const text = info.commands.join("\n");
  const copy = () => {
    void navigator.clipboard?.writeText(text).then(
      () => toasts.push({ tone: "success", title: "Commands copied" }),
      () => undefined,
    );
  };
  return (
    <div className="flex flex-col gap-2" data-testid="manual-update">
      <Alert tone="info">
        {updater.busy
          ? "An update is already running."
          : updater.configured
            ? `The updater service does not answer (${updater.error || "not running"}). Start it with docker compose --profile updater up -d, or update by hand:`
            : "The one-click update is not set up on this installation (docs/updates.md). Run this on the server instead:"}
      </Alert>
      <pre className="overflow-x-auto rounded-md border border-border bg-surface-2 p-3 font-mono text-xs">
        {text}
      </pre>
      <div>
        <Button size="sm" icon={<CopyIcon />} onClick={copy}>
          Copy commands
        </Button>
      </div>
    </div>
  );
}

function CheckCard({
  info,
  busy,
  onSave,
  onCheck,
}: {
  info: UpdatesInfo;
  busy: boolean;
  onSave: (patch: { enabled?: boolean; channel?: UpdateChannel }) => void;
  onCheck: () => void;
}) {
  const { check } = info;
  return (
    <Card title="Update check">
      <div className="flex flex-col gap-3 p-4 text-sm" data-testid="update-check">
        <Toggle
          label="Check for new releases"
          checked={check.enabled}
          disabled={busy || check.locked}
          onChange={(enabled) => onSave({ enabled })}
        />
        {check.locked && (
          <p className="text-xs text-fg-muted">
            Fixed by SUPERHET_UPDATE_CHECK on the server; remove it to use this switch.
          </p>
        )}
        <Select
          label="Releases to offer"
          value={check.configuredChannel}
          disabled={busy}
          onChange={(v) => onSave({ channel: v as UpdateChannel })}
          options={CHANNELS}
          className="max-w-sm"
        />
        <p className="text-xs text-fg-muted">
          When on, the server asks {check.source} for the list of releases every 6 hours (a
          conditional request, usually answered without a body). Nothing about this installation is
          sent except the version in the User-Agent. Switch it off to never contact GitHub; you can
          still update by hand.
        </p>
        {check.enabled && (
          <div className="flex flex-wrap items-center gap-3">
            <Button icon={<RefreshIcon />} onClick={onCheck} disabled={busy}>
              Check now
            </Button>
            <span className="text-xs text-fg-muted" data-testid="update-last-check">
              {check.lastSuccessMs !== null
                ? `Last checked ${formatRelative(check.lastSuccessMs)} (${formatDateTime(check.lastSuccessMs)})`
                : "Not checked yet"}
              {check.nextRunMs !== null && ` · next ${formatRelative(check.nextRunMs)}`}
            </span>
          </div>
        )}
        {check.lastError !== "" && (
          <Alert tone="warn">The last check failed: {check.lastError}</Alert>
        )}
        {check.enabled && !info.updateAvailable && check.lastSuccessMs !== null && (
          <p className="flex items-center gap-2" data-testid="up-to-date">
            <Badge tone="success" dot>
              Up to date
            </Badge>
            <span className="text-fg-muted">No newer release in this channel.</span>
          </p>
        )}
      </div>
    </Card>
  );
}

function ProgressCard({
  target,
  progress,
  onClose,
}: {
  target: string;
  progress: UpdateProgress;
  onClose: () => void;
}) {
  const { phase, job } = progress;
  const activeIndex = Math.max(
    0,
    STEPS.findIndex((s) => s.id === job?.step),
  );
  const title =
    phase === "done"
      ? `Updated to ${target}`
      : phase === "failed"
        ? "The update failed"
        : `Updating to ${target}`;
  return (
    <Card title={title}>
      <div className="flex flex-col gap-3 p-4 text-sm" data-testid="update-progress">
        <ol className="flex flex-wrap gap-2" aria-label="Update steps">
          {STEPS.map((s, i) => {
            const state =
              phase === "done" || i < activeIndex
                ? "done"
                : i === activeIndex && phase !== "failed"
                  ? "active"
                  : i === activeIndex
                    ? "failed"
                    : "todo";
            return (
              <li key={s.id}>
                <Badge
                  tone={
                    state === "done"
                      ? "success"
                      : state === "active"
                        ? "accent"
                        : state === "failed"
                          ? "danger"
                          : "neutral"
                  }
                  dot={state === "active"}
                >
                  {s.label}
                </Badge>
              </li>
            );
          })}
        </ol>
        {phase === "running" && (
          <p className="text-fg-muted">Working on it. This takes a few minutes.</p>
        )}
        {phase === "restarting" && (
          <Alert tone="info">
            Superhet is restarting with the new version. This page reconnects by itself.
          </Alert>
        )}
        {phase === "done" && (
          <Alert tone="info">
            The server now runs {progress.running}. Reload the page to load the new interface.
          </Alert>
        )}
        {phase === "failed" && <Alert tone="danger">{job?.message ?? "The update failed."}</Alert>}
        {job !== null && job.lines.length > 0 && (
          <pre
            className="max-h-64 overflow-auto rounded-md border border-border bg-surface-2 p-3 font-mono text-xs"
            data-testid="update-log"
          >
            {job.lines.join("\n")}
          </pre>
        )}
        {(phase === "done" || phase === "failed") && (
          <div className="flex gap-2">
            {phase === "done" && (
              <Button variant="primary" onClick={() => window.location.reload()}>
                Reload now
              </Button>
            )}
            {phase === "failed" && <Button onClick={onClose}>Close</Button>}
          </div>
        )}
      </div>
    </Card>
  );
}
