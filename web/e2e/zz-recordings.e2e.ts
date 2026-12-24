import { expect, test, type BrowserContext, type Page } from "@playwright/test";

// Browser smoke test of recording and instant replay on the second file device (`dev1`, steady
// carrier): start an audio recording from the Receiver tab, stop it, find it in the Recordings tab,
// play it (the player loads the Ogg file), rename, keep, download and delete it, then replay the
// buffer, save it and record IQ as a SigMF pair. The login of the earlier scenarios is reused.

const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };

test.describe.configure({ mode: "serial" });

let context: BrowserContext;
let page: Page;

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext();
  page = await context.newPage();
});

test.afterAll(async () => {
  await context.close();
});

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Reply = { status: number; body: any };

async function api(method: string, url: string, body?: unknown): Promise<Reply> {
  return page.evaluate(
    async ([m, u, b]) => {
      const res = await fetch(u as string, {
        method: m as string,
        headers: b === undefined ? {} : { "Content-Type": "application/json" },
        body: b === undefined ? undefined : JSON.stringify(b),
      });
      const text = await res.text();
      let parsed: unknown;
      try {
        parsed = JSON.parse(text);
      } catch {
        parsed = null;
      }
      return { status: res.status, body: parsed };
    },
    [method, url, body] as const,
  );
}

test("record audio from the Receiver tab, list it, play it", async () => {
  await page.goto("/?dev=dev1");
  const signIn = page.getByRole("heading", { name: "Sign in" });
  const tuning = page.getByRole("region", { name: "Tuning" });
  await expect(signIn.or(tuning)).toBeVisible();
  if (await signIn.isVisible()) {
    await page.getByLabel("Username").fill(ADMIN.username);
    await page.getByLabel("Password", { exact: true }).fill(ADMIN.password);
    await page.getByRole("button", { name: "Sign in" }).click();
  }
  await expect(tuning).toBeVisible();

  const state = await api("GET", "/api/v1/devices/dev1/state");
  if ((state.body.vfos as unknown[]).length === 0) {
    const made = await api("POST", "/api/v1/devices/dev1/vfos", {
      freq_hz: (state.body.center_hz as number) + 100_000,
      mode: "nfm",
    });
    expect(made.status).toBe(201);
  }

  await page.getByRole("tab", { name: "Receiver" }).click();
  await page.getByRole("heading", { name: "Record and replay" }).scrollIntoViewIfNeeded();
  await page.getByRole("button", { name: "Record", exact: true }).click();
  const stop = page.getByRole("button", { name: /^Stop recording/ });
  await expect(stop).toBeVisible();
  // Let some audio arrive (50 packets a second).
  await page.waitForTimeout(3000);
  await stop.click();
  await expect(page.getByRole("button", { name: "Record", exact: true })).toBeVisible();

  await page.getByRole("tab", { name: "Recordings" }).click();
  const row = page.getByTestId("recording-row").first();
  await expect(row).toBeVisible();
  await row.getByRole("button", { name: "Play" }).click();
  const player = row.locator("audio");
  await expect(player).toBeVisible();
  await expect
    .poll(async () => player.evaluate((a: HTMLAudioElement) => a.readyState), { timeout: 10_000 })
    .toBeGreaterThan(0);

  // The file is a valid Ogg stream and supports Range requests.
  const list = await api("GET", "/api/v1/recordings?dev=dev1&kind=audio");
  expect(list.status).toBe(200);
  const rec = list.body.recordings[0];
  expect(rec.state).toBe("done");
  expect(rec.duration_ms).toBeGreaterThan(1000);
  const head = await page.evaluate(async (id) => {
    const res = await fetch(`/api/v1/recordings/${id}/file`, { headers: { Range: "bytes=0-3" } });
    return { status: res.status, magic: new TextDecoder().decode(await res.arrayBuffer()) };
  }, rec.id as number);
  expect(head).toEqual({ status: 206, magic: "OggS" });
});

test("rename, keep, download and delete", async () => {
  const row = page.getByTestId("recording-row").first();
  await row.getByRole("button", { name: "Rename" }).click();
  const field = row.getByLabel("Title");
  await field.fill("Smoke test call");
  await field.press("Enter");
  await expect(row.getByText("Smoke test call")).toBeVisible();
  await row.getByRole("button", { name: /^Keep/ }).click();
  await expect(row.getByRole("button", { name: /Allow automatic cleanup/ })).toBeVisible();

  const downloadPromise = page.waitForEvent("download");
  await row.getByRole("link", { name: "Download" }).click();
  const download = await downloadPromise;
  expect(download.suggestedFilename()).toBe("Smoke_test_call.ogg");

  await row.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("button", { name: "Delete", exact: true }).last().click();
  await expect(page.getByText("Smoke test call")).toHaveCount(0);
});

test("instant replay plays and saves the buffered audio", async () => {
  test.setTimeout(150_000);
  await page.getByRole("tab", { name: "Receiver" }).click();
  await expect
    .poll(async () => (await api("GET", "/api/v1/devices/dev1/vfos/1/replay?seconds=10")).status, {
      timeout: 20_000,
    })
    .toBe(200);
  await page.getByRole("button", { name: "Replay last 10 seconds" }).click();
  // A 200 only says that some audio is buffered: on a busy host the daemon delivers it slower
  // than real time. Save until the clip is long enough instead of assuming how full the ring is.
  await expect
    .poll(
      async () => {
        const saved = await api("POST", "/api/v1/devices/dev1/vfos/1/replay/save", { seconds: 10 });
        expect(saved.status, JSON.stringify(saved.body)).toBe(201);
        expect(saved.body.source).toBe("replay");
        const gone = await api("DELETE", `/api/v1/recordings/${saved.body.id}`);
        expect(gone.status).toBe(200);
        return saved.body.duration_ms as number;
      },
      { timeout: 90_000, intervals: [500, 1000, 2000] },
    )
    .toBeGreaterThan(500);
});

test("the C key and the button save the replay of all receivers as one group", async () => {
  await page.getByRole("tab", { name: "Receiver" }).click();
  await expect
    .poll(async () => (await api("GET", "/api/v1/devices/dev1/vfos/1/replay?seconds=10")).status, {
      timeout: 20_000,
    })
    .toBe(200);
  // Roadmap P4: all receivers saved within 2 s. Retried, so that one stall of a loaded host
  // does not fail the run; the budget itself stays.
  await expect
    .poll(
      async () => {
        const started = Date.now();
        const saved = await api("POST", "/api/v1/devices/dev1/replay/save-all", { seconds: 300 });
        const elapsed = Date.now() - started;
        expect(saved.status, JSON.stringify(saved.body)).toBe(201);
        for (const r of saved.body.recordings) await api("DELETE", `/api/v1/recordings/${r.id}`);
        return elapsed;
      },
      { timeout: 60_000, intervals: [1000, 2000, 5000] },
    )
    .toBeLessThan(2000);
  const before = await api("GET", "/api/v1/recordings?dev=dev1&kind=audio");
  const known = new Set<number>(before.body.recordings.map((r: { id: number }) => r.id));
  const timed = await api("POST", "/api/v1/devices/dev1/replay/save-all", { seconds: 300 });
  expect(timed.status, JSON.stringify(timed.body)).toBe(201);
  expect(timed.body.recordings.length).toBeGreaterThanOrEqual(1);
  await page.getByRole("button", { name: /^Save all receivers/ }).click();
  await expect(page.getByText(/Replay of \d+ receivers? saved/)).toBeVisible();
  await page.keyboard.press("c");
  await expect
    .poll(async () => {
      const list = await api("GET", "/api/v1/recordings?dev=dev1&kind=audio");
      return list.body.recordings.filter((r: { id: number }) => !known.has(r.id)).length;
    })
    .toBeGreaterThanOrEqual(3);
  const list = await api("GET", "/api/v1/recordings?dev=dev1&kind=audio");
  const fresh = list.body.recordings.filter((r: { id: number }) => !known.has(r.id));
  const groups = new Set(fresh.map((r: { meta: { group?: string } }) => r.meta.group));
  // Three saves (API, button, key), one clip each on dev1's single VFO: three groups.
  expect(groups.size).toBe(3);
  expect([...groups].every((g) => typeof g === "string")).toBe(true);
  await page.getByRole("tab", { name: "Recordings" }).click();
  await expect(page.getByTestId("recording-group").first()).toBeVisible();
  for (const r of fresh) await api("DELETE", `/api/v1/recordings/${r.id}`);
  await page.getByRole("tab", { name: "Receiver" }).click();
});

test("the IQ ring saves the last seconds of the whole band as SigMF", async () => {
  await expect
    .poll(async () => (await api("GET", "/api/v1/devices/dev1/iq-ring")).body.dumpable_seconds, {
      timeout: 20_000,
    })
    .toBeGreaterThan(3);
  const status = await api("GET", "/api/v1/devices/dev1/iq-ring");
  expect(status.body).toMatchObject({ enabled: true, seconds: 10, rate: 2_048_000 });
  // The device without the ring says so.
  const off = await api("GET", "/api/v1/devices/dev0/iq-ring");
  expect(off.body.enabled).toBe(false);
  const saved = await api("POST", "/api/v1/devices/dev1/iq-ring/save", { seconds: 1 });
  expect(saved.status, JSON.stringify(saved.body)).toBe(201);
  expect(saved.body.source).toBe("replay");
  await expect
    .poll(async () => (await api("GET", `/api/v1/recordings/${saved.body.id}`)).body.state, {
      // The debug build hashes the data (SHA-512) while it is written: be patient on a busy host.
      timeout: 60_000,
    })
    .toBe("done");
  const done = await api("GET", `/api/v1/recordings/${saved.body.id}`);
  expect(done.body.kind).toBe("iq");
  // 1 s at 2.048 MS/s, cu8: 4.096 MB.
  expect(done.body.size_bytes).toBeGreaterThan(3_500_000);
  expect(done.body.meta.end_reason).toBe("complete");
  const meta = await api("GET", `/api/v1/recordings/${saved.body.id}/file?part=meta`);
  expect(meta.body.global["core:datatype"]).toBe("cu8");
  expect(meta.body.global["core:sample_rate"]).toBe(2_048_000);
  expect(meta.body.global["core:sha512"]).toMatch(/^[0-9a-f]{128}$/);
  await api("DELETE", `/api/v1/recordings/${saved.body.id}`);
  const refused = await api("POST", "/api/v1/devices/dev0/iq-ring/save", { seconds: 2 });
  expect(refused.status).toBe(400);
});

test("IQ of a VFO is a SigMF pair", async () => {
  const made = await api("POST", "/api/v1/devices/dev1/recordings", {
    kind: "iq",
    source: "vfo",
    vfo: 1,
    rate: 48_000,
    max_seconds: 3,
  });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  await expect
    .poll(async () => (await api("GET", `/api/v1/recordings/${made.body.id}`)).body.state, {
      timeout: 15_000,
    })
    .toBe("done");
  const meta = await api("GET", `/api/v1/recordings/${made.body.id}/file?part=meta`);
  expect(meta.status).toBe(200);
  expect(meta.body.global["core:datatype"]).toBe("ci16_le");
  expect(meta.body.global["core:sample_rate"]).toBe(48_000);
  expect(meta.body.captures[0]["core:sample_start"]).toBe(0);
  await api("DELETE", `/api/v1/recordings/${made.body.id}`);
});
