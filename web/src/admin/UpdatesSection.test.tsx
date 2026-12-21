import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { HttpError } from "../http";
import {
  parseJob,
  parseUpdates,
  sameVersion,
  type UpdateJob,
  type UpdatesApi,
  type UpdatesInfo,
} from "./updatesApi";
import { UpdatesSection } from "./UpdatesSection";
import { useUpdateProgress } from "./useUpdateProgress";

const raw = {
  v: 1,
  build: {
    version: "0.1.0-alpha.3",
    git_sha: "0123456789abcdef0123456789abcdef01234567",
    build_date: "2026-12-01T10:00:00Z",
    kind: "release",
    release_url: "https://github.com/BxnnyG/superhet/releases/tag/v0.1.0-alpha.3",
  },
  check: {
    enabled: true,
    locked: false,
    channel: "prerelease",
    configured_channel: "auto",
    last_attempt_ms: 1_000,
    last_success_ms: 1_000,
    last_error: "",
    next_run_ms: null,
    source: "api.github.com",
  },
  update_available: true,
  latest: "0.1.0-alpha.5",
  newer: [
    {
      tag: "v0.1.0-alpha.5",
      version: "0.1.0-alpha.5",
      name: "Alpha 5",
      prerelease: true,
      published_at: "2026-12-10T00:00:00Z",
      body: "## Changes\n- **fast** thing <script>window.__pwned = 1</script>",
    },
    {
      tag: "v0.1.0-alpha.4",
      version: "0.1.0-alpha.4",
      name: "Alpha 4",
      prerelease: true,
      published_at: "",
      body: "older notes",
    },
  ],
  commands: ["cd <dir>", "curl -fsSL https://example.invalid/install.sh | sh -s -- --update"],
  updater: { configured: true, reachable: true },
};

function fakeApi(over: Partial<UpdatesApi> = {}): UpdatesApi {
  return {
    get: vi.fn(async () => parseUpdates(raw)),
    saveSettings: vi.fn(async () => parseUpdates(raw)),
    checkNow: vi.fn(async () => parseUpdates(raw)),
    apply: vi.fn(async () => null),
    job: vi.fn(async () => null),
    publicVersion: vi.fn(async () => "0.1.0-alpha.3"),
    ...over,
  };
}

function job(over: Partial<UpdateJob> = {}): UpdateJob {
  return {
    id: 1,
    version: "0.1.0-alpha.5",
    state: "running",
    step: "pull",
    startedMs: 1,
    finishedMs: null,
    message: "",
    lines: ["superhet-api Pulling"],
    ...over,
  };
}

describe("parsing", () => {
  it("reads the admin document", () => {
    const info: UpdatesInfo = parseUpdates(raw);
    expect(info.build.kind).toBe("release");
    expect(info.newer.map((r) => r.version)).toEqual(["0.1.0-alpha.5", "0.1.0-alpha.4"]);
    expect(info.updater).toMatchObject({ configured: true, reachable: true, busy: false });
    expect(parseUpdates(null).build.version).toBe("unknown");
  });

  it("reads a job with or without the wrapper", () => {
    expect(
      parseJob({ job: { id: 3, state: "failed", version: "1.0.0", lines: ["x"] } }),
    ).toMatchObject({ id: 3, state: "failed", lines: ["x"] });
    expect(parseJob({ job: null })).toBeNull();
    expect(parseJob({ id: 2, state: "succeeded" })?.state).toBe("succeeded");
  });

  it("compares versions without v and build metadata", () => {
    expect(sameVersion("v1.2.3", "1.2.3+dev")).toBe(true);
    expect(sameVersion("1.2.3", "1.2.4")).toBe(false);
  });
});

describe("UpdatesSection", () => {
  it("shows the version, the notes as text and offers the update", async () => {
    const api = fakeApi();
    render(<UpdatesSection api={api} />);
    expect(await screen.findByTestId("about-version")).toHaveTextContent("0.1.0-alpha.3");
    expect(screen.getByTestId("about-sha")).toHaveTextContent("0123456789ab");
    const card = screen.getByTestId("update-available");
    expect(card).toHaveTextContent("fast");
    // Markup in release notes stays text.
    expect(card.querySelector("script")).toBeNull();
    expect(card).toHaveTextContent("<script>");
    expect(screen.getByRole("button", { name: /Update to 0.1.0-alpha.5/ })).toBeInTheDocument();
    expect(screen.queryByTestId("manual-update")).toBeNull();
  });

  it("shows the shell commands when the updater is not available", async () => {
    const api = fakeApi({
      get: vi.fn(async () =>
        parseUpdates({ ...raw, updater: { configured: false, reachable: false } }),
      ),
    });
    render(<UpdatesSection api={api} />);
    const manual = await screen.findByTestId("manual-update");
    expect(manual).toHaveTextContent("install.sh | sh -s -- --update");
    expect(screen.queryByRole("button", { name: /Update to/ })).toBeNull();
  });

  it("backs up and starts the update after confirmation", async () => {
    const api = fakeApi({ apply: vi.fn(async () => job()) });
    render(<UpdatesSection api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: /Update to 0.1.0-alpha.5/ }));
    fireEvent.click(screen.getByRole("button", { name: "Back up and update" }));
    await waitFor(() => expect(api.apply).toHaveBeenCalledWith("0.1.0-alpha.5", false));
    expect(await screen.findByTestId("update-progress")).toBeInTheDocument();
  });

  it("asks before updating without a backup when the backup failed", async () => {
    const apply = vi
      .fn()
      .mockRejectedValueOnce(new HttpError(409, "backup_failed", "the backup failed (disk full)"))
      .mockResolvedValueOnce(job());
    render(<UpdatesSection api={fakeApi({ apply })} />);
    fireEvent.click(await screen.findByRole("button", { name: /Update to 0.1.0-alpha.5/ }));
    fireEvent.click(screen.getByRole("button", { name: "Back up and update" }));
    fireEvent.click(await screen.findByRole("button", { name: "Update anyway" }));
    await waitFor(() => expect(apply).toHaveBeenLastCalledWith("0.1.0-alpha.5", true));
  });

  it("saves the switch and the channel", async () => {
    const api = fakeApi();
    render(<UpdatesSection api={api} />);
    fireEvent.click(await screen.findByRole("switch", { name: "Check for new releases" }));
    await waitFor(() => expect(api.saveSettings).toHaveBeenCalledWith({ enabled: false }));
  });

  it("disables the switch when the environment fixes it", async () => {
    const api = fakeApi({
      get: vi.fn(async () =>
        parseUpdates({ ...raw, check: { ...raw.check, locked: true, enabled: false } }),
      ),
    });
    render(<UpdatesSection api={api} />);
    expect(await screen.findByRole("switch", { name: "Check for new releases" })).toBeDisabled();
    expect(screen.getByText(/SUPERHET_UPDATE_CHECK/)).toBeInTheDocument();
  });

  it("picks up a running update after a page reload", async () => {
    const api = fakeApi({ job: vi.fn(async () => job()) });
    render(<UpdatesSection api={api} />);
    expect(await screen.findByTestId("update-log")).toHaveTextContent("superhet-api Pulling");
  });
});

describe("useUpdateProgress", () => {
  it("follows the job, survives the restart and confirms the new version", async () => {
    vi.useFakeTimers();
    try {
      const answers: Array<{ job: UpdateJob | Error; version: string | null }> = [
        { job: job(), version: "0.1.0-alpha.3" },
        { job: new Error("down"), version: null },
        { job: job({ state: "succeeded", step: "done" }), version: "0.1.0-alpha.3" },
        { job: job({ state: "succeeded", step: "done" }), version: "0.1.0-alpha.5" },
      ];
      let i = 0;
      const api = fakeApi({
        job: vi.fn(async () => {
          const a = answers[Math.min(i, answers.length - 1)];
          if (a?.job instanceof Error) throw a.job;
          return a?.job ?? null;
        }),
        publicVersion: vi.fn(async () => {
          const v = answers[Math.min(i, answers.length - 1)]?.version ?? null;
          i += 1;
          return v;
        }),
      });
      const { result } = renderHook(() => useUpdateProgress(api, "0.1.0-alpha.5", 1000));
      const phases: string[] = [];
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      if (result.current) phases.push(result.current.phase);
      for (let n = 0; n < 4; n++) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(1000);
        });
        if (result.current) phases.push(result.current.phase);
      }
      expect(phases[0]).toBe("running");
      expect(phases).toContain("restarting");
      expect(result.current?.phase).toBe("done");
      expect(result.current?.running).toBe("0.1.0-alpha.5");
    } finally {
      vi.useRealTimers();
    }
  });

  it("reports a failed job with its message", async () => {
    const api = fakeApi({
      job: vi.fn(async () => job({ state: "failed", message: "pull failed" })),
    });
    const { result } = renderHook(() => useUpdateProgress(api, "0.1.0-alpha.5", 1000));
    await waitFor(() => expect(result.current?.phase).toBe("failed"));
    expect(result.current?.job?.message).toBe("pull failed");
  });
});
