import { expect, test, type BrowserContext, type Page } from "@playwright/test";

// Browser smoke test of the workspace (docs/ui-design.md, "Workspace"): two receivers each run a
// POCSAG decoder (the stack has a stand-in multimon-ng) and show up as tabs of the decoder dock;
// one panel is floated, dragged, resized (pointer and keyboard), opened in its own window (content
// stays live, audio keeps arriving, closing returns it), a reload restores the layout, and a phone
// sized window has no floating panels. The ADS-B view floats like a decoder. The login of the
// earlier scenarios is reused. WORKSPACE_SHOTS=<dir> also writes screenshots.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const DEVICE = "/api/v1/devices/dev0";
const SHOTS = process.env.WORKSPACE_SHOTS;
const DESKTOP = { width: 1440, height: 900 };

test.describe.configure({ mode: "serial" });

let context: BrowserContext;
let page: Page;
let audioFrames = 0;

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ viewport: DESKTOP });
  page = await context.newPage();
  page.on("websocket", (ws) => {
    if (ws.url().includes("/ws/audio")) ws.on("framereceived", () => audioFrames++);
  });
});

test.afterAll(async () => {
  await stopAll().catch(() => undefined);
  await context.close();
});

async function api(method: string, url: string, body?: unknown) {
  return page.evaluate(
    async ([m, u, b]) => {
      const res = await fetch(u as string, {
        method: m as string,
        headers: b === undefined ? {} : { "Content-Type": "application/json" },
        body: b === undefined ? undefined : JSON.stringify(b),
      });
      const text = await res.text();
      return { status: res.status, body: text === "" ? null : JSON.parse(text) };
    },
    [method, url, body] as const,
  );
}

const instances = async () =>
  (await api("GET", "/api/v1/plugin-instances")).body.instances as { id: string; vfo: number }[];
const vfos = async () => (await api("GET", `${DEVICE}/state`)).body.vfos as { id: number }[];

async function stopAll() {
  for (const i of await instances()) await api("POST", `/api/v1/plugin-instances/${i.id}/stop`);
  await expect.poll(async () => (await instances()).length, { timeout: 30_000 }).toBe(0);
}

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

const vfoButton = (id: number) => page.getByRole("button", { name: new RegExp(`^VFO ${id} `) });
const tab = (id: number) => page.getByRole("tab", { name: new RegExp(`^POCSAG VFO ${id}`) });
const floating = () => page.getByRole("group", { name: /\(floating\)$/ });

async function startPocsag(vfo: number) {
  await vfoButton(vfo).click();
  await page.getByRole("combobox", { name: "Digital mode" }).selectOption({ label: "POCSAG" });
  const notice = page.getByRole("dialog", { name: "Start POCSAG" });
  await notice.waitFor({ timeout: 5_000 }).catch(() => undefined);
  if (await notice.isVisible()) {
    await notice.getByRole("switch").click();
    await notice.getByRole("button", { name: "Start POCSAG" }).click();
    await expect(notice).toBeHidden();
  }
  await expect(tab(vfo)).toBeVisible({ timeout: 30_000 });
}

async function shot(target: Page, name: string) {
  if (SHOTS === undefined) return;
  for (const colorScheme of ["dark", "light"] as const) {
    await target.emulateMedia({ colorScheme });
    await target.waitForTimeout(400);
    await target.screenshot({ path: `${SHOTS}/${name}-${colorScheme}.png` });
  }
  await target.emulateMedia({ colorScheme: null });
}

let ids: number[] = [];

test("every running decoder has a dock tab, and a VFO selection brings its own to the front", async () => {
  await signInAsAdmin();
  await page.evaluate(() => localStorage.removeItem("superhet.workspace.v1"));
  await stopAll();
  const state = (await api("GET", `${DEVICE}/state`)).body as { center_hz: number };
  for (let n = (await vfos()).length; n < 2; n++) {
    const made = await api("POST", `${DEVICE}/vfos`, {
      freq_hz: state.center_hz + n * 100_000,
      mode: "nfm",
    });
    expect(made.status).toBe(201);
  }
  ids = (await vfos()).map((v) => v.id).slice(0, 2);
  await page.reload();
  await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
  const [a, b] = ids as [number, number];
  await startPocsag(a);
  await startPocsag(b);
  await expect(tab(b)).toHaveAttribute("aria-selected", "true");
  await vfoButton(a).click();
  await expect(tab(a)).toHaveAttribute("aria-selected", "true");
  await expect(tab(b)).toBeVisible();
  const dock = page.getByTestId("digital-dock");
  await expect(dock).toContainText(`VFO ${a}`);
  await expect(dock).toContainText("Running", { timeout: 30_000 });

  // The dock is resizable and keeps its height whatever it shows.
  const area = page.getByTestId("dock-area");
  const before = (await area.boundingBox())!.height;
  const handle = page.getByRole("separator", { name: "Decoder dock height" });
  const at = (await handle.boundingBox())!;
  await page.mouse.move(at.x + 300, at.y + at.height / 2);
  await page.mouse.down();
  await page.mouse.move(at.x + 300, at.y - 60, { steps: 5 });
  await page.mouse.up();
  const grown = (await area.boundingBox())!.height;
  expect(grown).toBeGreaterThan(before + 40);
  await tab(b).click();
  expect((await area.boundingBox())!.height).toBeCloseTo(grown, 0);
  await shot(page, "1440-docked");
});

test("a panel floats, is dragged and resized with pointer and keyboard, and stays on screen", async () => {
  const [a, b] = ids as [number, number];
  await tab(a).click();
  await page.getByRole("button", { name: `Float POCSAG · VFO ${a}` }).click();
  const float = floating();
  await expect(float).toBeVisible();
  await expect(float.getByTestId("digital-dock")).toBeVisible();
  await expect(tab(a)).toContainText("floating");
  // Selecting the other receiver does not hide it.
  await vfoButton(b).click();
  await expect(float).toBeVisible();
  await expect(tab(b)).toHaveAttribute("aria-selected", "true");

  const start = (await float.boundingBox())!;
  const title = float.getByTestId("float-title");
  const bar = (await title.boundingBox())!;
  await page.mouse.move(bar.x + 60, bar.y + 10);
  await page.mouse.down();
  await page.mouse.move(bar.x + 160, bar.y - 40, { steps: 5 });
  await page.mouse.up();
  const moved = (await float.boundingBox())!;
  expect(moved.x).toBeCloseTo(start.x + 100, 0);
  expect(moved.y).toBeCloseTo(start.y - 50, 0);

  const corner = (await float.getByTestId("float-resize").boundingBox())!;
  await page.mouse.move(corner.x + 8, corner.y + 8);
  await page.mouse.down();
  await page.mouse.move(corner.x - 72, corner.y - 32, { steps: 5 });
  await page.mouse.up();
  const resized = (await float.boundingBox())!;
  expect(resized.width).toBeCloseTo(moved.width - 80, 0);
  expect(resized.height).toBeCloseTo(moved.height - 40, 0);

  // Keyboard: the window menu, then arrow keys (which must not tune the receiver).
  const freq = async () => JSON.stringify(await vfos());
  const tuned = await freq();
  await float.getByRole("button", { name: "Window menu" }).click();
  await float.getByRole("button", { name: "Move with arrow keys" }).click();
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Enter");
  const keyed = (await float.boundingBox())!;
  expect(keyed.x).toBeCloseTo(resized.x - 20, 0);
  expect(keyed.y).toBeCloseTo(resized.y - 20, 0);
  expect(await freq()).toBe(tuned);

  // Never lost: a smaller window pulls it back inside.
  await page.setViewportSize({ width: 960, height: 600 });
  await expect
    .poll(async () => {
      const box = (await float.boundingBox())!;
      return box.x >= 0 && box.y >= 0 && box.x + box.width <= 960 && box.y + box.height <= 600;
    })
    .toBe(true);
  await page.setViewportSize(DESKTOP);
  await shot(page, "1440-floating");
});

test("an own window shows live content, keeps the audio running and gives the panel back", async () => {
  const [a] = ids as [number, number];
  await page.getByRole("button", { name: "Audio off" }).click();
  await expect(page.getByRole("button", { name: "Audio on" })).toBeVisible();
  await expect.poll(() => audioFrames, { timeout: 20_000 }).toBeGreaterThan(0);

  const opened = context.waitForEvent("page");
  await floating()
    .getByRole("button", { name: `Open POCSAG · VFO ${a} in its own window` })
    .click();
  const popup = await opened;
  await expect(floating()).toBeHidden();
  const dock = popup.getByTestId("digital-dock");
  await expect(dock).toBeVisible();
  await expect(popup).toHaveTitle(`POCSAG · VFO ${a} · Superhet`);
  // Styled like the app, standards mode, and the content keeps updating.
  await expect.poll(() => popup.evaluate(() => document.compatMode)).toBe("CSS1Compat");
  await expect(popup.getByTestId("panel-window")).toHaveCSS("display", "flex");
  await dock.getByRole("radio", { name: "Log" }).click();
  const rows = dock.getByRole("row").filter({ hasText: "e2e" });
  await expect(rows.first()).toBeVisible({ timeout: 45_000 });
  const count = await rows.count();
  await expect.poll(() => rows.count(), { timeout: 30_000 }).toBeGreaterThan(count);
  const frames = audioFrames;
  await expect.poll(() => audioFrames, { timeout: 20_000 }).toBeGreaterThan(frames + 5);

  // The theme follows.
  await page.locator('button[aria-label="Settings"]').click();
  await page.getByRole("radio", { name: "Light" }).click();
  await expect(popup.locator("html")).toHaveAttribute("data-theme", "light");
  await page.getByRole("radio", { name: "System" }).click();
  await expect(popup.locator("html")).not.toHaveAttribute("data-theme", "light");
  await page.keyboard.press("Escape");

  // Shortcuts work in the window too: "]" hides the inspector of the main window.
  const inspector = page.getByRole("complementary", { name: "Inspector" });
  await expect(inspector).toBeVisible();
  await popup.getByTestId("panel-window").click({ position: { x: 5, y: 5 } });
  await popup.keyboard.press("]");
  await expect(inspector).toBeHidden();
  await popup.keyboard.press("]");
  await expect(inspector).toBeVisible();
  await shot(popup, "window");

  await popup.close();
  await expect(floating()).toBeVisible();
  await expect(floating().getByTestId("digital-dock")).toBeVisible();
  // Back home, its controls still work (a closing document would have taken their listeners).
  await floating().getByRole("button", { name: "Settings" }).click();
  await expect(floating().getByRole("combobox", { name: "Signal polarity" })).toBeVisible();
});

test("a reload restores the layout, presets and reset rearrange it", async () => {
  const [a] = ids as [number, number];
  const before = (await floating().boundingBox())!;
  await page.reload();
  await expect(floating()).toBeVisible({ timeout: 30_000 });
  const after = (await floating().boundingBox())!;
  for (const k of ["x", "y", "width", "height"] as const)
    expect(after[k]).toBeCloseTo(before[k], 0);

  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("combobox").fill("side by side");
  await page.keyboard.press("Enter");
  await expect(floating()).toBeHidden();
  const area = page.getByTestId("dock-area");
  await expect(tab(a)).toBeVisible();
  expect((await area.boundingBox())!.width).toBeLessThan(900);
  await expect(page.getByRole("separator", { name: "Decoder dock width" })).toBeVisible();
  await shot(page, "1440-side-by-side");

  const inspectorEdge = page.getByRole("separator", { name: "Inspector width" });
  const inspector = page.getByRole("complementary", { name: "Inspector" });
  const width = (await inspector.boundingBox())!.width;
  await inspectorEdge.focus();
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  expect((await inspector.boundingBox())!.width).toBeCloseTo(width + 32, 0);

  await page.getByRole("button", { name: "Window menu" }).click();
  await page.getByRole("button", { name: "Reset layout" }).click();
  await expect(page.getByRole("separator", { name: "Decoder dock height" })).toBeVisible();
  expect((await inspector.boundingBox())!.width).toBeCloseTo(width, 0);
});

test("a phone sized window has no floating panels", async () => {
  const [a, b] = ids as [number, number];
  await tab(a).click();
  await page.getByRole("button", { name: `Float POCSAG · VFO ${a}` }).click();
  await expect(floating()).toBeVisible();
  await page.setViewportSize({ width: 375, height: 812 });
  await expect(floating()).toBeHidden();
  await expect(tab(a)).toBeVisible();
  await expect(tab(b)).toBeVisible();
  await tab(a).click();
  await expect(page.getByTestId("digital-dock")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Float / })).toHaveCount(0);
  await expect(page.getByRole("separator", { name: /Decoder dock/ })).toHaveCount(0);
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
  await shot(page, "375-phone");
  await page.setViewportSize(DESKTOP);
  await expect(floating()).toBeVisible();
  await stopAll();
  await expect(floating()).toBeHidden();
  await expect(page.getByTestId("digital-dock")).toBeHidden();
  await page.evaluate(() => localStorage.removeItem("superhet.workspace.v1"));
});

test("the ADS-B view floats like a panel and returns to full screen", async () => {
  await context.route("https://tile.openstreetmap.org/**", (route) =>
    route.fulfill({
      status: 200,
      contentType: "image/png",
      body: Buffer.from(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
        "base64",
      ),
    }),
  );
  await signInAsAdmin();
  await page.getByRole("tab", { name: "ADS-B", exact: true }).click();
  const panel = page.getByTestId("adsb-panel");
  await panel.getByRole("button", { name: "Start ADS-B…" }).click();
  await page
    .getByRole("dialog", { name: /Start ADS-B/ })
    .getByRole("button", { name: "Start ADS-B" })
    .click();
  const view = page.getByTestId("adsb-view");
  await expect(view).toBeVisible({ timeout: 45_000 });
  await view.getByRole("button", { name: "Float ADS-B aircraft" }).click();
  await expect(floating()).toBeVisible();
  await expect(floating().getByTestId("adsb-view")).toBeVisible();
  await expect(floating().getByRole("application")).toBeVisible();
  await shot(page, "1440-adsb-floating");

  const opened = context.waitForEvent("page");
  await floating().getByRole("button", { name: "Open ADS-B aircraft in its own window" }).click();
  const popup = await opened;
  await expect(popup.getByTestId("adsb-view")).toBeVisible();
  await expect(popup.getByRole("application")).toBeVisible();
  await popup.close();
  await expect(floating()).toBeVisible();
  await floating().getByRole("button", { name: "Dock ADS-B aircraft" }).click();
  await expect(floating()).toBeHidden();
  await expect(view).toBeVisible();
  await view.getByRole("button", { name: "Close the ADS-B view" }).click();
  await expect(view).toBeHidden();
  await stopAll();
});
