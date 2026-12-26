import { expect, test, type BrowserContext, type Page } from "@playwright/test";

// A decoder ends with its VFO, and a tab that runs an older web UI than the server says so.
// The bundled POCSAG plugin runs with the stand-in multimon-ng of scripts/e2e-stack.sh. The
// server update is simulated in the browser: another version from /api/v1/version, a dropped
// event socket and a chunk that answers 404.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const POCSAG = "org.superhet.decoder.pocsag";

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

/** A same-origin JSON request with the session of the page. */
async function api<T>(method: string, url: string, body?: unknown): Promise<T> {
  return page.evaluate(
    async ([m, u, b]) => {
      const res = await fetch(u ?? "", {
        method: m,
        headers: b ? { "content-type": "application/json" } : {},
        body: b || undefined,
      });
      if (!res.ok) throw new Error(`${m} ${u}: ${res.status} ${await res.text()}`);
      return (res.status === 204 ? null : await res.json()) as unknown;
    },
    [method, url, body === undefined ? "" : JSON.stringify(body)],
  ) as Promise<T>;
}

async function instanceIds(): Promise<string[]> {
  const reply = await api<{ instances: { id: string }[] }>("GET", "/api/v1/plugin-instances");
  return reply.instances.map((i) => i.id);
}

test("deleting a VFO removes its decoder and keeps the others", async () => {
  await signInAsAdmin();
  const start = async (freq_hz: number) => {
    const made = await api<{ vfo: { id: number } }>("POST", "/api/v1/devices/dev0/vfos", {
      freq_hz,
      mode: "nfm",
    });
    const reply = await api<{ instance: { id: string } }>("POST", "/api/v1/plugin-instances", {
      plugin_id: POCSAG,
      device: "dev0",
      vfo: made.vfo.id,
    });
    return { vfo: made.vfo.id, instance: reply.instance.id };
  };
  const device = await api<{ center_hz: number }>("GET", "/api/v1/devices/dev0/state");
  const doomed = await start(device.center_hz);
  // Far outside the window while the tuning is locked: listed, but paused.
  await api("POST", "/api/v1/devices/dev0/lock");
  const paused = await start(device.center_hz + 50_000_000);

  await api("DELETE", `/api/v1/devices/dev0/vfos/${doomed.vfo}`);
  await expect.poll(instanceIds, { timeout: 30_000 }).not.toContain(doomed.instance);
  // Two more sweeps: the paused VFO's decoder stays.
  await page.waitForTimeout(11_000);
  expect(await instanceIds()).toContain(paused.instance);

  await api("POST", `/api/v1/plugin-instances/${paused.instance}/stop`);
  await api("DELETE", `/api/v1/devices/dev0/vfos/${paused.vfo}`);
  await api("DELETE", "/api/v1/devices/dev0/lock");
});

test("a tab older than the server offers a reload after its socket reconnects", async () => {
  let version: string | null = null;
  await page.route("**/api/v1/version", (route) =>
    version === null ? route.continue() : route.fulfill({ json: { version } }),
  );
  let drop: (() => Promise<void>) | null = null;
  await page.routeWebSocket(/\/state(\?|$)/, (socket) => {
    socket.connectToServer();
    drop = () => socket.close();
  });
  await page.goto("/");
  await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
  const notice = page.getByTestId("update-notice");
  await expect(notice).toHaveCount(0);

  version = "9.9.9";
  await (drop as (() => Promise<void>) | null)?.();
  await expect(notice).toContainText("updated to 9.9.9");
  await notice.getByRole("button", { name: "Dismiss" }).click();
  await expect(notice).toHaveCount(0);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("a chunk that is gone leads to the notice and the receiver stays", async () => {
  const other = await context.newPage();
  await other.route("**/assets/AdminConsole*.js", (route) => route.fulfill({ status: 404 }));
  await other.goto("/admin/updates");
  await expect(other.getByTestId("update-notice")).toContainText("could not be loaded");
  await expect(other.getByText("This part of Superhet could not be loaded")).toBeVisible();
  await other.unrouteAll();
  await other.getByTestId("update-notice").getByRole("button", { name: "Reload" }).click();
  await expect(other.getByTestId("about-version")).toBeVisible();
  await expect(other.getByTestId("update-notice")).toHaveCount(0);
  await other.close();
});
