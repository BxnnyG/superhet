// Save the IQ ring and report success only once the whole file is written.

import { toasts } from "../ui";
import { type Recording, type RecordingsApi, recordingsApi } from "./api";
import { endReason } from "./model";

const KEY = "replay-save-iq";

/** The row `id` once it stopped recording; null when it is gone (nothing was written). */
async function finished(
  api: RecordingsApi,
  device: string,
  id: number,
  intervalMs: number,
): Promise<Recording | null> {
  for (;;) {
    await new Promise((resolve) => window.setTimeout(resolve, intervalMs));
    const { items } = await api.list({ dev: device, kind: "iq", limit: 50 });
    const row = items.find((r) => r.id === id);
    if (row === undefined) return null;
    if (row.state !== "recording") return row;
  }
}

/** Save the last `seconds` of the IQ ring of `device` and say how it went. */
export async function saveIqReplay(
  device: string,
  seconds: number,
  api: RecordingsApi = recordingsApi,
  intervalMs = 1000,
): Promise<void> {
  try {
    const started = await api.saveIqRing(device, seconds);
    toasts.push({ key: KEY, tone: "info", title: "Saving IQ replay", body: started.title });
    const row =
      started.state === "recording" ? await finished(api, device, started.id, intervalMs) : started;
    if (row !== null && row.state === "done" && row.meta.incomplete !== true) {
      toasts.push({ key: KEY, tone: "success", title: "IQ replay saved", body: row.title });
    } else {
      toasts.push({
        key: KEY,
        tone: "danger",
        title: row === null ? "IQ replay not saved" : "IQ replay is incomplete",
        body: (row && endReason(row)) ?? "See the Recordings tab.",
      });
    }
  } catch (e) {
    toasts.push({
      key: KEY,
      tone: "danger",
      title: "Cannot save the IQ replay",
      body: e instanceof Error ? e.message : String(e),
    });
  }
}
