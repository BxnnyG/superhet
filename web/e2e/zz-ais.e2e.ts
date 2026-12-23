import { expect, test, type BrowserContext, type Page } from "@playwright/test";

// Browser smoke test of the AIS vessel panel (docs/plugins-ais.md, ADR-0038): the operator starts
// AIS from the Digital select, the map view lists the vessels of a stand-in AIS-catcher
// (crates/superhet-plugin-adapters/tests/ais-fleet/fleet.py, python3, started by
// scripts/e2e-stack.sh) through the real adapter, host, history and event path. The panel shows
// the flag, the hull, the track coloured by speed and "seen before" from the decoder history;
// the list filters, the speed unit switches and the view works on a phone screen.
// OpenStreetMap is never contacted: the tile requests are answered here.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const EVER_GIVEN = 244670316;

// A 1x1 transparent PNG.
const PIXEL = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
  "base64",
);

test.describe.configure({ mode: "serial" });

let context: BrowserContext;
let page: Page;

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext();
  await context.route("https://tile.openstreetmap.org/**", (route) =>
    route.fulfill({ status: 200, contentType: "image/png", body: PIXEL }),
  );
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

const rowOf = (mmsi: number) => page.getByTestId(`ais-row-${mmsi}`);

test("AIS starts from the Digital select and the map view lists the fleet", async () => {
  await signInAsAdmin();
  await page.getByRole("combobox", { name: "Digital mode" }).selectOption({ label: "AIS" });
  const notice = page.getByRole("dialog", { name: "Start AIS" });
  await notice.getByRole("switch").click();
  await notice.getByRole("button", { name: "Start AIS" }).click();
  await expect(notice).toBeHidden();

  const dock = page.getByTestId("digital-dock");
  await expect(dock).toContainText("Running", { timeout: 30_000 });
  // Every cycle of the stand-in is an event with a new position for the cargo ship.
  await expect(dock.getByRole("row").filter({ hasText: "EVER GIVEN" }).first()).toBeVisible({
    timeout: 45_000,
  });
  await dock.getByRole("radio", { name: "Map" }).click();
  // The vessel view opens full screen, like the ADS-B view.
  await expect(page.getByRole("dialog", { name: "AIS vessels" })).toBeVisible();
  const view = page.getByTestId("ais-map-view");
  await expect(view).toBeVisible();
  await expect(view.getByTestId("ais-count")).toContainText("6 vessels", { timeout: 30_000 });
  await expect(rowOf(EVER_GIVEN)).toContainText("EVER GIVEN");
  await expect(rowOf(EVER_GIVEN)).toContainText("kn");
});

test("the vessel panel shows identity, flag, hull, speed-coloured track and history", async () => {
  await rowOf(EVER_GIVEN).click();
  const panel = page.getByTestId("ais-details");
  await expect(panel.getByRole("heading", { name: /EVER GIVEN/ })).toBeVisible();
  await expect(panel).toContainText("Netherlands (NL, MID 244)");
  await expect(panel).toContainText("PH1234");
  await expect(panel).toContainText("9321483");
  await expect(panel).toContainText("Dangerous goods, category X");
  await expect(panel).toContainText("NLRTM");
  await expect(panel).toContainText("UTC");
  await expect(panel).toContainText("14.5 m");
  await expect(panel).toContainText("Turning to starboard");
  await expect(panel).toContainText("antenna 300 m from the bow, 100 m from the stern");
  await expect(panel.getByTestId("ais-hull")).toHaveAccessibleName(/400 m long, 58 m wide/);
  await expect(panel.getByTitle("Position report (class A, scheduled)")).toBeVisible();
  await expect(panel.getByTitle("Static and voyage data (class A)")).toBeVisible();

  // The track grows with every cycle and is drawn in speed colours (the 4 px segments of the
  // selected vessel): more than one stroke colour among them.
  await expect
    .poll(
      () =>
        page
          .locator('.sh-map .leaflet-overlay-pane path[stroke-width="4"]')
          .evaluateAll((paths) => new Set(paths.map((p) => p.getAttribute("stroke"))).size),
      { timeout: 45_000 },
    )
    .toBeGreaterThan(1);
  await expect(panel.getByTestId("ais-legend")).toContainText("over 20 kn");

  // "Seen before" is the decoder history of this very vessel.
  await expect(panel.getByTestId("ais-seen")).toContainText("history entries", {
    timeout: 20_000,
  });
  await expect(panel.getByTestId("ais-seen")).toContainText("Heard as EVER GIVEN");

  // Links out stay.
  const links = panel.getByRole("region", { name: "Elsewhere" }).getByRole("link");
  await expect(links).toHaveCount(4);
  await expect(links.nth(1)).toHaveAttribute("href", /marinetraffic\.com.*244670316/);

  // The unit applies everywhere and is remembered.
  await page.getByRole("radio", { name: "km/h" }).first().click();
  await expect(panel).toContainText("km/h");
  await page.reload();
  await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
  const dock = page.getByTestId("digital-dock");
  await dock.getByRole("radio", { name: "Map" }).click();
  await expect(rowOf(EVER_GIVEN)).toContainText("km/h", { timeout: 30_000 });
  await page.getByRole("radio", { name: "kn" }).first().click();
  await expect(rowOf(EVER_GIVEN)).toContainText("kn");
});

test("the list filters by type and movement, and the panel adapts to other stations", async () => {
  const count = page.getByTestId("ais-count");
  await page.getByRole("combobox", { name: "Vessel type" }).selectOption("tanker");
  await expect(count).toContainText("1 of 6 vessels");
  await expect(rowOf(211000002)).toBeVisible();
  await expect(rowOf(EVER_GIVEN)).toBeHidden();
  await page.getByRole("combobox", { name: "Vessel type" }).selectOption("all");

  await page.getByRole("combobox", { name: "Movement" }).selectOption("moored");
  await expect(rowOf(211000002)).toBeVisible();
  await expect(rowOf(EVER_GIVEN)).toBeHidden();
  await page.getByRole("combobox", { name: "Movement" }).selectOption("moving");
  await expect(rowOf(EVER_GIVEN)).toBeVisible();
  await expect(rowOf(211000002)).toBeHidden();
  await page.getByRole("combobox", { name: "Movement" }).selectOption("all");

  await page.getByRole("searchbox", { name: "Search vessels" }).fill("fairway");
  await expect(count).toContainText("1 of 6 vessels");
  await rowOf(992111001).click();
  const panel = page.getByTestId("ais-details");
  await expect(panel).toContainText("Port hand mark");
  await expect(panel).toContainText("Aid to navigation");
  await expect(panel.getByRole("region", { name: "Movement" })).toHaveCount(0);
  await panel.getByRole("button", { name: "Close details" }).click();
  await page.getByRole("searchbox", { name: "Search vessels" }).fill("");
  await expect(count).toContainText("6 vessels");
});

test("the full-screen view works on a phone and folds back into the dock", async () => {
  const full = page.getByRole("dialog", { name: "AIS vessels" });
  await expect(full).toBeVisible();
  await expect(full).toContainText("6 heard");
  await rowOf(EVER_GIVEN).click();
  await expect(full.getByTestId("ais-details")).toBeVisible();

  await page.setViewportSize({ width: 375, height: 812 });
  // Nothing sticks out sideways and the panel is reachable by scrolling it.
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
  const box = await full.getByTestId("ais-details").boundingBox();
  expect(box).not.toBeNull();
  expect((box?.x ?? -1) + (box?.width ?? 0)).toBeLessThanOrEqual(375 + 1);
  await expect(full.getByTestId("ais-hull")).toBeAttached();
  await full.getByTestId("ais-details").getByRole("button", { name: "Close details" }).click();
  // The list rows are touch-sized.
  const row = await rowOf(EVER_GIVEN).boundingBox();
  expect(row?.height ?? 0).toBeGreaterThanOrEqual(44);
  await page.screenshot({ path: test.info().outputPath("ais-phone.png") });

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.screenshot({ path: test.info().outputPath("ais-desktop.png") });
  // Escape folds it back into the dock's small map, Expand opens it again.
  await page.keyboard.press("Escape");
  await expect(full).toBeHidden();
  await expect(page.getByTestId("ais-map-view")).toBeVisible();
  await page.getByRole("button", { name: "Expand" }).click();
  await expect(full).toBeVisible();
  await full.getByRole("button", { name: "Close the full-screen view" }).click();
  await expect(full).toBeHidden();
});

test("AIS stops again when the receiver goes back to an analog mode", async () => {
  const mode = page.getByRole("radiogroup", { name: "Mode" });
  await mode.getByRole("radio", { name: "WFM" }).click();
  await expect(page.getByTestId("digital-dock")).toBeHidden({ timeout: 20_000 });
});
