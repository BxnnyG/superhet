import { useEffect, useState } from "react";
import { sameVersion, type UpdateJob, type UpdatesApi } from "./updatesApi";

/**
 * Where an update is, as seen from the browser:
 * - `running`: the updater reports a running job
 * - `restarting`: the api does not answer (it is being replaced) or the job is finished but the
 *   api still reports the old version
 * - `done`: the api reports the target version
 * - `failed`: the updater reports a failed job
 */
export type UpdatePhase = "running" | "restarting" | "done" | "failed";

export interface UpdateProgress {
  phase: UpdatePhase;
  job: UpdateJob | null;
  /** The version the api reports (null while it does not answer). */
  running: string | null;
}

/**
 * Follows an update to `target` until it is done or failed. The api restarts in the middle of it,
 * so every poll asks for the job and for the public version separately: the version endpoint is
 * what confirms the new release, whatever the job endpoint can say at that moment.
 */
export function useUpdateProgress(
  api: UpdatesApi,
  target: string | null,
  intervalMs = 1500,
): UpdateProgress | null {
  const [progress, setProgress] = useState<{ target: string; value: UpdateProgress } | null>(null);

  useEffect(() => {
    if (target === null) return;
    const ctrl = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let last: UpdateJob | null = null;

    const poll = async () => {
      let job: UpdateJob | null = last;
      let jobOk = true;
      try {
        const fresh = await api.job(ctrl.signal);
        if (fresh && sameVersion(fresh.version, target)) {
          job = fresh;
          last = fresh;
        }
      } catch {
        jobOk = false;
      }
      const running = await api.publicVersion(ctrl.signal);
      if (ctrl.signal.aborted) return;
      let phase: UpdatePhase = "running";
      if (running !== null && sameVersion(running, target)) phase = "done";
      else if (job?.state === "failed") phase = "failed";
      else if (!jobOk || running === null || job?.state === "succeeded") phase = "restarting";
      setProgress({ target, value: { phase, job, running } });
      if (phase === "done" || phase === "failed") return;
      timer = setTimeout(() => void poll(), intervalMs);
    };
    void poll();
    return () => {
      ctrl.abort();
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [api, target, intervalMs]);

  return target !== null && progress?.target === target ? progress.value : null;
}
