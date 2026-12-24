import { afterEach, describe, expect, it, vi } from "vitest";
import { toasts } from "../ui";
import type { Recording, RecordingsApi } from "./api";
import { saveIqReplay } from "./saveIq";

const row = (state: Recording["state"], meta: Record<string, unknown> = {}) =>
  ({ id: 7, title: "IQ replay", state, meta }) as unknown as Recording;

async function run(end: Recording) {
  const push = vi.spyOn(toasts, "push");
  const api = {
    saveIqRing: () => Promise.resolve(row("recording")),
    list: vi
      .fn()
      .mockResolvedValueOnce({ items: [row("recording")], nextBefore: null })
      .mockResolvedValue({ items: [end], nextBefore: null }),
  } as unknown as RecordingsApi;
  await saveIqReplay("dev0", 10, api, 1);
  return push.mock.calls.map(([t]) => `${t.tone}: ${t.title}`);
}

describe("saveIqReplay", () => {
  afterEach(() => vi.restoreAllMocks());

  it("reports success only when the whole dump is written", async () => {
    expect(await run(row("done"))).toEqual(["info: Saving IQ replay", "success: IQ replay saved"]);
  });

  it("reports an incomplete save as a problem", async () => {
    const calls = await run(row("failed", { incomplete: true, end_reason: "overrun" }));
    expect(calls.at(-1)).toBe("danger: IQ replay is incomplete");
  });
});
