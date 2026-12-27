import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { readFile } from "node:fs/promises";
import path from "node:path";

// Browser smoke test of the plugin UI (ROADMAP P2): the admin sees the bundled plugins, installs
// the reference plugin from a path, starts it on the VFO of the file device, sees its state and
// its events in the Decoders tab (generic view, source filter, details, CSV export), and stops it
// in the admin console. The stack comes from scripts/e2e-stack.sh (plugin host with a private
// plugin directory; python3 runs plugins/example-echo). The first-party decoders are bundled but
// need multimon-ng / direwolf / rtl_433, which the golden tests of the adapter crate cover.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const ECHO_SRC =
  process.env.E2E_PLUGIN_SRC ?? path.resolve(process.cwd(), "..", "plugins", "example-echo");
const ECHO_ID = "org.superhet.example.echo";

test.describe.configure({ mode: "serial" });

// One signed-in browser context for the whole scenario (the login rate limit is per address).
let context: BrowserContext;
let page: Page;

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext();
  page = await context.newPage();
});

test.afterAll(async () => {
  await context.close();
});

/** Sign in as the administrator, creating the account if this is the first test to run. */
async function signInAsAdmin() {
  await page.goto("/");
  const setup = page.getByRole("heading", { name: "Set up Superhet" });
  const signIn = page.getByRole("heading", { name: "Sign in" });
  const tuning = page.getByRole("region", { name: "Tuning" });
  await expect(setup.or(signIn).or(tuning)).toBeVisible();
  if (await setup.isVisible()) {
    await page.getByLabel("Username").fill(ADMIN.username);
    await page.getByLabel("Password", { exact: true }).fill(ADMIN.password);
    await page.getByLabel("Confirm password").fill(ADMIN.password);
    await page.getByLabel("Setup token").fill(SETUP_TOKEN);
    await page.getByRole("button", { name: "Create account" }).click();
  } else if (await signIn.isVisible()) {
    await page.getByLabel("Username").fill(ADMIN.username);
    await page.getByLabel("Password", { exact: true }).fill(ADMIN.password);
    await page.getByRole("button", { name: "Sign in" }).click();
  }
  await expect(tuning).toBeVisible();
}

async function openDecoders() {
  await page.getByRole("tab", { name: "Decoders" }).click();
  const panel = page.getByRole("tabpanel", { name: "Decoders" });
  await expect(panel).toBeVisible();
  return panel;
}

test("the admin sees the bundled plugins and installs the example plugin from a path", async () => {
  await signInAsAdmin();
  await page.goto("/admin/plugins");
  const list = page.getByRole("list", { name: "Installed plugins" });
  const pocsag = list.getByTestId("plugin-org.superhet.decoder.pocsag");
  await expect(pocsag).toContainText("POCSAG / FLEX pagers");
  await expect(pocsag).toContainText("Bundled");
  await expect(pocsag).toContainText("AGPL-3.0-only");
  await expect(pocsag).toContainText("Install notice");
  await expect(list.getByTestId(`plugin-${ECHO_ID}`)).toHaveCount(0);

  await page.getByRole("button", { name: "Install from path" }).click();
  const dialog = page.getByRole("dialog", { name: "Install a plugin" });
  await dialog.getByLabel("Directory with plugin.toml").fill(ECHO_SRC);
  await dialog.getByRole("button", { name: "Install", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Example echo installed" })).toBeVisible();
  await page.getByRole("button", { name: "OK" }).click();
  await expect(list.getByTestId(`plugin-${ECHO_ID}`)).toContainText("decoder");

  // A second install of the same version is refused with the host's reason.
  await page.getByRole("button", { name: "Install from path" }).click();
  const again = page.getByRole("dialog", { name: "Install a plugin" });
  await again.getByLabel("Directory with plugin.toml").fill(ECHO_SRC);
  await again.getByRole("button", { name: "Install", exact: true }).click();
  await expect(again.getByRole("alert")).toBeVisible();
  await again.getByRole("button", { name: "Cancel" }).click();
});

test("an operator starts a decoder on the VFO and sees its state and events", async () => {
  await page.goto("/");
  await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
  const panel = await openDecoders();

  await panel.getByRole("button", { name: "Start Example echo" }).click();
  const dialog = page.getByRole("dialog", { name: "Start Example echo" });
  await dialog.getByLabel(/Config \(JSON/).fill('{"mode":"normal"}');
  await dialog.getByRole("button", { name: "Start", exact: true }).click();
  await expect(dialog).toBeHidden();

  // State in the picker and on the VFO tab.
  const running = panel.getByRole("list", { name: "Running on this VFO" });
  await expect(running).toContainText("Example echo");
  await expect(running).toContainText("Running", { timeout: 30_000 });
  await expect(page.getByRole("img", { name: /^Decoders: Example echo/ })).toBeVisible();

  // Its events arrive in the log with the generic view.
  const events = panel.getByRole("list", { name: "Decoder events" });
  await expect(events.getByRole("listitem").first()).toContainText("echo.block", {
    timeout: 45_000,
  });

  // Source filter: the plugin's events, then the built-in detectors (none).
  const source = panel.getByRole("combobox", { name: "Source" });
  await source.selectOption({ label: "Example echo" });
  await expect(events.getByRole("listitem").first()).toContainText("echo.block");
  await source.selectOption({ label: "Built-in detectors" });
  await expect(panel.getByText("No matching events")).toBeVisible();
  await source.selectOption({ label: "All sources" });
  await expect(events.getByRole("listitem").first()).toContainText("echo.block");

  // Details of an event. The reference plugin emits many events per second; freeze the list so the
  // row does not move under the pointer.
  await panel.getByRole("button", { name: "Pause", exact: true }).click();
  await panel.getByRole("button", { name: "Event details" }).first().click();
  const details = page.getByRole("dialog");
  await expect(details).toContainText("Raw data");
  await expect(details).toContainText(ECHO_ID);
  await details.getByRole("button", { name: "Close", exact: true }).first().click();
  await expect(details).toBeHidden();
  await panel.getByRole("button", { name: /^Resume/ }).click();

  // CSV export carries the source column.
  await panel.getByRole("button", { name: "More log actions" }).click();
  const download = page.waitForEvent("download");
  await page.getByRole("menuitem", { name: "Export CSV" }).click();
  const file = await (await download).path();
  const csv = await readFile(file, "utf8");
  expect(csv.split("\r\n")[0]).toBe("time,ts_ms,device,vfo,freq_hz,mode,kind,value,meta,source");
  expect(csv).toContain(`echo.block`);
  expect(csv).toContain(ECHO_ID);

  // The admin's history page shows the same events with device and VFO, filters them by plugin and
  // exports exactly that filter (streamed CSV with the whole-history columns).
  await page.goto("/admin/decoder-history");
  const history = page.getByRole("table", { name: "Decoder events" });
  await expect(history.getByRole("row").nth(1)).toContainText("echo.block", { timeout: 30_000 });
  await expect(page.getByTestId("history-overview")).toContainText("Stored events");
  await page.getByLabel("Plugin", { exact: true }).selectOption(ECHO_ID);
  await page.getByRole("button", { name: /^Apply filters/ }).click();
  await expect(history.getByRole("row").nth(1)).toContainText("echo.block");
  await expect(page.getByTestId("history-totals")).toContainText("matching events");
  const historyDownload = page.waitForEvent("download");
  await page.getByRole("link", { name: "Export CSV" }).click();
  const historyCsv = await readFile(await (await historyDownload).path(), "utf8");
  expect(historyCsv.split("\r\n")[0]).toBe(
    "time,ts_ms,id,device,vfo,freq_hz,source,kind,mode,message,data",
  );
  expect(historyCsv).toContain("echo.block");
  expect(historyCsv).toContain(ECHO_ID);
});

test("the plugin's panel runs in a sandboxed frame, shows its data and cannot reach the app", async () => {
  await page.goto("/");
  await page.getByRole("tab", { name: "Plugins" }).click();
  const frameEl = page.locator("iframe[title='Echo view']");
  await expect(frameEl).toHaveAttribute("sandbox", "allow-scripts");

  // The panel talks to the app through the bridge only: it learns its plugin, then the instance
  // and the plugin's own events.
  const panel = page.frameLocator("iframe[title='Echo view']");
  await expect(panel.getByRole("status")).toContainText(`Connected to ${ECHO_ID}`);
  await expect(panel.getByRole("list", { name: "Instances" })).toContainText("running", {
    timeout: 30_000,
  });
  await expect(panel.getByRole("list", { name: "Events" })).toContainText("echo.", {
    timeout: 45_000,
  });

  // The admin may tune: the request goes through the bridge and is answered.
  await panel.getByRole("button", { name: /^Tune to/ }).click();
  await expect(panel.locator("#tune-note")).toHaveText("Tuned.");

  // From the app's side the frame is a foreign document (opaque origin), and inside it there is
  // no cookie, no storage, no API and no access to the app.
  expect(
    await page.evaluate(
      () => document.querySelector<HTMLIFrameElement>("iframe[title='Echo view']")?.contentDocument,
    ),
  ).toBeNull();
  const inner = page.frames().find((f) => f.url().includes("/api/v1/plugin-ui/"));
  expect(inner).toBeDefined();
  const probe = await inner!.evaluate(async () => {
    const attempt = async (f: () => unknown) => {
      try {
        return String(await f());
      } catch (e) {
        return `blocked: ${(e as Error).name}`;
      }
    };
    return {
      cookie: await attempt(() => document.cookie),
      storage: await attempt(() => window.localStorage.length),
      top: await attempt(() => window.top?.document.title),
      api: await attempt(() => fetch("/api/v1/plugin-instances").then((r) => r.status)),
      // A beacon is "queued" (true) whatever happens to it; the CSP report tells.
      beacon: await new Promise<string>((resolve) => {
        document.addEventListener("securitypolicyviolation", (e) => resolve(e.effectiveDirective), {
          once: true,
        });
        navigator.sendBeacon("/api/v1/plugin-instances", "x");
        setTimeout(() => resolve("not blocked"), 3000);
      }),
    };
  });
  expect(probe.cookie).toMatch(/^blocked/);
  expect(probe.storage).toMatch(/^blocked/);
  expect(probe.top).toMatch(/^blocked/);
  expect(probe.api).toMatch(/^blocked/);
  expect(probe.beacon).toBe("connect-src");

  // Opened outside a frame the page is sandboxed all the same, and nothing outside its UI
  // directory is served.
  const url = `/api/v1/plugin-ui/${ECHO_ID}/index.html`;
  const direct = await page.request.get(url);
  expect(direct.status()).toBe(200);
  expect(direct.headers()["content-security-policy"]).toContain("sandbox allow-scripts;");
  expect(direct.headers()["content-security-policy"]).not.toContain("allow-same-origin");
  for (const path of [
    "..%2fplugin.toml",
    "%2e%2e/plugin.toml",
    "plugin.toml",
    "bin/example-echo",
  ]) {
    const res = await page.request.get(`/api/v1/plugin-ui/${ECHO_ID}/${path}`);
    expect([400, 404], path).toContain(res.status());
  }
});

test("the admin console lists the instance and stops it", async () => {
  await page.goto("/admin/plugins");
  const table = page.getByRole("table", { name: "Plugin instances" });
  const row = table.getByRole("row").filter({ hasText: "Example echo" });
  await expect(row).toContainText("Running", { timeout: 30_000 });
  await expect(row).toContainText("VFO");
  await row.getByRole("button", { name: /^Stop / }).click();
  await expect(page.getByText("Nothing is running")).toBeVisible({ timeout: 15_000 });

  // A plugin with no instance can be removed again.
  await page.getByRole("button", { name: "Remove Example echo" }).click();
  await page
    .getByRole("dialog", { name: "Remove Example echo?" })
    .getByRole("button", { name: "Remove", exact: true })
    .click();
  await expect(page.getByTestId(`plugin-${ECHO_ID}`)).toHaveCount(0);
});

/** Plugin instances of the POCSAG plugin as the API reports them. */
async function pocsagInstances() {
  return page.evaluate(async () => {
    const res = await fetch("/api/v1/plugin-instances");
    const body = (await res.json()) as {
      instances: { id: string; plugin_id: string; config: unknown; reconfigures: number }[];
    };
    return body.instances.filter((i) => i.plugin_id === "org.superhet.decoder.pocsag");
  });
}

// scripts/e2e-stack.sh puts a stand-in for multimon-ng on the PATH (a page per second; the
// inverted decoder prints other text), so the real adapter, host and event path are exercised.
test("the Digital mode starts POCSAG, shows its output, applies settings live and stops on analog", async () => {
  await page.goto("/");
  await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
  const mode = page.getByRole("radiogroup", { name: "Mode" });
  await mode.getByRole("radio", { name: "AM" }).click();
  await expect(mode.getByRole("radio", { name: "AM" })).toBeChecked();

  // One click on the mode bar: the preset, the plugin and the output panel.
  await page.getByRole("combobox", { name: "Digital mode" }).selectOption({ label: "POCSAG" });
  const notice = page.getByRole("dialog", { name: "Start POCSAG" });
  await notice.getByRole("switch").click();
  await notice.getByRole("button", { name: "Start POCSAG" }).click();
  await expect(notice).toBeHidden();
  await expect(mode.getByRole("radio", { name: "NFM" })).toBeChecked();

  const dock = page.getByTestId("digital-dock");
  await expect(dock).toContainText("Running", { timeout: 30_000 });
  const rows = dock.getByRole("row");
  // Pages are first shown per address; the single pages are in the log.
  await expect(
    dock.getByRole("table", { name: "Pager addresses" }).getByRole("row", { name: /1234567/ }),
  ).toBeVisible({ timeout: 45_000 });
  await dock.getByRole("radio", { name: "Log" }).click();
  await expect(rows.filter({ hasText: "e2e normal page" }).first()).toBeVisible({
    timeout: 45_000,
  });
  await expect(rows.filter({ hasText: "RIC 1234567" }).first()).toBeVisible();
  // Liveness: samples arrive and pages are counted.
  await expect(dock.getByTestId("facts-input")).not.toHaveText("none yet");
  await expect(dock.getByTestId("facts-decoded")).toContainText("pages");

  const before = await pocsagInstances();
  expect(before).toHaveLength(1);
  const id = before[0]?.id;

  // Settings apply live: no stop and start, the instance keeps its id and its history.
  await dock.getByRole("button", { name: "Settings" }).click();
  await dock.getByRole("combobox", { name: "Signal polarity" }).selectOption({ label: "Inverted" });
  await expect(dock.getByRole("status")).toContainText("Applied", { timeout: 20_000 });
  const after = await pocsagInstances();
  expect(after).toHaveLength(1);
  expect(after[0]?.id).toBe(id);
  expect(after[0]?.config).toEqual({ invert: true });
  expect(after[0]?.reconfigures).toBe(1);
  await expect(rows.filter({ hasText: "e2e inverted page" }).first()).toBeVisible({
    timeout: 45_000,
  });
  await expect(rows.filter({ hasText: "e2e normal page" }).first()).toBeVisible();

  // Back to an analog mode: the decoder stops and the panel goes away.
  await mode.getByRole("radio", { name: "WFM" }).click();
  await expect(dock).toBeHidden({ timeout: 20_000 });
  await expect.poll(async () => (await pocsagInstances()).length).toBe(0);
});

// Their tools are not part of the test stack: the plugins stay up and say so. What counts here is
// that the select offers them and that they start.
test("digital voice, TETRA and DRM can be started from the Digital mode", async () => {
  const running = () =>
    page.evaluate(async () => {
      const body = (await (await fetch("/api/v1/plugin-instances")).json()) as {
        instances: { plugin_id: string }[];
      };
      return body.instances.map((i) => i.plugin_id);
    });
  const select = page.getByRole("combobox", { name: "Digital mode" });
  const dock = page.getByTestId("digital-dock");
  for (const [label, id] of [
    ["DMR", "org.superhet.decoder.dsd"],
    ["TETRA", "org.superhet.decoder.tetra"],
    ["DRM", "org.superhet.decoder.drm"],
  ] as const) {
    await select.selectOption({ label });
    const notice = page.getByRole("dialog", { name: `Start ${label}` });
    await notice.getByRole("switch").click();
    await notice.getByRole("button", { name: `Start ${label}` }).click();
    await expect(notice).toBeHidden();
    await expect.poll(running, { timeout: 20_000 }).toContain(id);
    await expect(dock).toContainText("Running", { timeout: 30_000 });
    if (label === "TETRA") {
      const air = page.getByRole("combobox", { name: "TETRA air interface" });
      for (const mode of ["TMO", "DMO"]) {
        await air.selectOption({ label: mode });
        await expect(air).toHaveValue(mode.toLowerCase());
        await expect(air).toBeEnabled();
        await expect(dock).toContainText("Running", { timeout: 30_000 });
      }
    }
    await select.selectOption({ label: "Analog" });
    await expect.poll(running, { timeout: 20_000 }).not.toContain(id);
  }
});

// The test stack has no tetra-rx, so the decoder's status and its control endpoint are stood in
// for; starting the decoder and tuning the receiver are real.
test("the TETRA monitor shows the timeslots, holds one, tunes a neighbour and fits a phone", async () => {
  const select = page.getByRole("combobox", { name: "Digital mode" });
  const dock = page.getByTestId("digital-dock");
  await select.selectOption({ label: "TETRA" });
  await expect(dock).toContainText("Running", { timeout: 30_000 });
  const tuned = Number(/([\d.]+) MHz/.exec(await dock.locator("header").innerText())?.[1]);
  const neighbourHz = Math.round(tuned * 1e6) + 25_000;

  const sent: Record<string, unknown>[] = [];
  let voice: Record<string, unknown> = { mode: "auto", blocked: [], preferred: [] };
  await page.route("**/api/v1/plugin-instances/*/status", (route) => {
    const now = Date.now();
    return route.fulfill({
      headers: { date: new Date(now).toUTCString() },
      json: {
        status: {
          tool: { state: "ready" },
          codec: { state: "missing", searched: ["SUPERHET_TETRA_CODEC_DIR is not set"] },
          signal: { sync: true, offset_hz: 80, burst_rate: 71 },
          cell: { mcc: 901, mnc: 9999, cc: 17, la: 412, dl_hz: 439_987_500, load: 1 },
          neighbours: [{ dl_hz: neighbourHz, la: 413, load: 2, last_seen_unix_ms: now }],
          slots: [{ slot: 1, use: "common-control", last_seen_unix_ms: now }],
          ssis: [{ ssi: 9001, kind: "group", calls: 2, last_heard_unix_ms: now }],
          now: [
            {
              call: "a",
              dst: 9001,
              src: 2630001,
              slots: [2],
              encrypted: false,
              started_unix_ms: now - 14_000,
            },
          ],
          timeline: [
            { slot: 1, use: "common-control", from_unix_ms: now - 120_000 },
            {
              slot: 2,
              use: "traffic",
              from_unix_ms: now - 14_000,
              call: "a",
              dst: 9001,
              encrypted: false,
            },
            {
              slot: 3,
              use: "traffic",
              from_unix_ms: now - 50_000,
              to_unix_ms: now - 30_000,
              dst: 9010,
              encrypted: true,
            },
            {
              slot: 4,
              use: "traffic",
              from_unix_ms: now - 45_000,
              to_unix_ms: now - 25_000,
              dst: 9002,
              encrypted: false,
            },
          ],
          audio: { ...voice, silent: "no-codec" },
          calls: 3,
          messages: 0,
        },
      },
    });
  });
  await page.route("**/api/v1/plugin-instances/*/control", (route) => {
    const message = route.request().postDataJSON() as Record<string, unknown>;
    sent.push(message);
    voice = {
      mode: message.mode,
      ...(message.mode === "slot" ? { selected_slot: message.slot } : {}),
      blocked: message.blocked,
      preferred: message.preferred,
    };
    return route.fulfill({ json: { ok: true } });
  });

  const monitor = dock.getByTestId("tetra-monitor");
  await expect(monitor.getByTestId("tetra-cell-line")).toContainText("Cell in sync");
  for (const slot of [1, 2, 3, 4]) {
    await expect(monitor.getByTestId(`tetra-slot-${slot}`)).toBeVisible();
  }
  await expect(monitor.getByTestId("tetra-slot-2")).toContainText("Group 9001");
  await expect(monitor.getByTestId("tetra-slot-3").getByTestId("tetra-block")).toBeVisible();

  const hold = monitor.getByTestId("tetra-slot-3").getByRole("button");
  await hold.click();
  await expect(hold).toHaveAttribute("aria-pressed", "true");
  expect(sent.at(-1)).toEqual({ cmd: "voice", mode: "slot", slot: 3, blocked: [], preferred: [] });
  await monitor.getByRole("button", { name: "Auto" }).click();
  await expect(hold).toHaveAttribute("aria-pressed", "false");

  await monitor.getByRole("radio", { name: "Neighbours 1" }).click();
  await monitor.getByRole("button", { name: /^Tune to / }).click();
  await expect(monitor.getByRole("table", { name: "Neighbour cells" })).toContainText("tuned");

  const desktop = page.viewportSize();
  await page.setViewportSize({ width: 375, height: 812 });
  await monitor.getByRole("radio", { name: "Calls" }).click();
  await expect(monitor.getByTestId("tetra-slot-2")).toBeVisible();
  const overflow = () =>
    monitor.evaluate((el) => ({
      page: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      monitor: el.scrollWidth - el.clientWidth,
      details: (() => {
        const region = el.querySelector('[aria-label="TETRA details"]');
        return region === null ? -1 : region.scrollWidth - region.clientWidth;
      })(),
    }));
  for (const tab of [/^Calls/, /^Neighbours/, /^Groups/, /^Cell/, /^Messages/]) {
    await monitor.getByRole("radio", { name: tab }).click();
    expect(await overflow()).toEqual({ page: 0, monitor: 0, details: 0 });
  }
  if (desktop !== null) await page.setViewportSize(desktop);

  await page.unroute("**/api/v1/plugin-instances/*/status");
  await page.unroute("**/api/v1/plugin-instances/*/control");
  await select.selectOption({ label: "Analog" });
  await expect(dock).toBeHidden({ timeout: 20_000 });
});
