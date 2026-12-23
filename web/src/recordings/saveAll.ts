// "Save everything": one call (button, palette or key) saves the replay buffer of every receiver
// as a group of clips, and says what happened.

import { toasts } from "../ui";
import { type RecordingsApi, recordingsApi } from "./api";

/** Ask for this much; the server cuts it to what it buffers (`SUPERHET_REPLAY_SECONDS`). */
export const SAVE_ALL_SECONDS = 300;

/** Save the replay of all receivers of `device` now and report the result in a notice. */
export async function saveAllReplays(
  device: string,
  api: RecordingsApi = recordingsApi,
  seconds: number = SAVE_ALL_SECONDS,
): Promise<boolean> {
  try {
    const saved = await api.saveAllReplays(device, seconds);
    const n = saved.recordings.length;
    const skipped = saved.skipped.length;
    toasts.push({
      key: "replay-save-all",
      tone: "success",
      title: n === 1 ? "Replay of 1 receiver saved" : `Replay of ${n} receivers saved`,
      body:
        skipped > 0
          ? `${skipped} had nothing buffered yet. Find the clips in the Recordings tab.`
          : "Find the clips in the Recordings tab.",
    });
    return true;
  } catch (e) {
    toasts.push({
      key: "replay-save-all",
      tone: "danger",
      title: "Cannot save the replay",
      body: e instanceof Error ? e.message : String(e),
    });
    return false;
  }
}
