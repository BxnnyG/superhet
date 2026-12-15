import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { FLEET, fleetLookup, fleetReply } from "./adsb-fleet";

// Phone layout smoke test: every top-level view is opened at 375x812 and 430x932 (and once on a
// desktop viewport to prove nothing regressed) and must not overflow horizontally, i.e. no visible
// element may stick out of the viewport unless a scroll container of its own holds it. The bottom
// bar and its "More" sheet must keep 44 px touch targets. Screenshots go to
// e2e/artifacts/mobile/<E2E_SHOT_LABEL, default "after">/ (not committed).
// File name sorts after zz-devices and before zz-recordings; ADS-B and DAB are started and stopped
// again here so the exclusive plugins keep taking turns on the device.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const SHOTS = `e2e/artifacts/mobile/${process.env.E2E_SHOT_LABEL ?? "after"}`;

const SIZES = [
  { name: "375x812", width: 375, height: 812, phone: true },
  { name: "430x932", width: 430, height: 932, phone: true },
  { name: "1280x800", width: 1280, height: 800, phone: false },
] as const;
type Size = (typeof SIZES)[number];

const PIXEL = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
  "base64",
);

const ADMIN_SECTIONS = [
  "users",
  "sessions",
  "audit",
  "bans",
  "devices",
  "plugins",
  "adsb-data",
  "notifications",
  "guests",
  "share",
  "sso",
  "client-info",
  "audit-settings",
  "limits",
  "backup",
];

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

/**
 * Visible elements that stick out of the viewport sideways without a scroll container of their own
 * (overflow-x auto/scroll, or a Leaflet map) holding them. Text with an ellipsis is fine: its box
 * stays inside the viewport.
 */
async function overflowOffenders(): Promise<string[]> {
  return page.evaluate(() => {
    const vw = document.documentElement.clientWidth;
    const out: string[] = [];
    const describe = (el: Element) => {
      const r = el.getBoundingClientRect();
      const label = el.getAttribute("aria-label") ?? el.textContent?.trim().slice(0, 24) ?? "";
      return `${el.tagName.toLowerCase()}${el.id ? "#" + el.id : ""}[${label}] ${Math.round(r.left)}..${Math.round(r.right)} of ${vw}`;
    };
    // The page itself must not scroll sideways, nor the areas that scroll vertically (<main>, the
    // inspector body, dialogs): their content has to fit the width.
    for (const el of document.body.querySelectorAll("main, #inspector-panel, [role='dialog']")) {
      const st = getComputedStyle(el);
      if (st.visibility === "hidden" || st.display === "none") continue;
      if (/(auto|scroll)/.test(st.overflowX) && el.scrollWidth > el.clientWidth + 1) {
        out.push(`${describe(el)} scrolls sideways (${el.scrollWidth} > ${el.clientWidth})`);
      }
    }
    for (const el of document.body.querySelectorAll("*")) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      if (r.right <= vw + 1 && r.left >= -1) continue;
      const style = getComputedStyle(el);
      if (style.visibility === "hidden" || style.display === "none" || style.opacity === "0")
        continue;
      // Screen-reader-only boxes are 1 px and clipped.
      if (r.width <= 1 || r.height <= 1) continue;
      let held = false;
      let hiddenAncestor = false;
      for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
        const ps = getComputedStyle(p);
        if (ps.visibility === "hidden" || ps.display === "none") hiddenAncestor = true;
        // Only a scroll container (or a map) holds content on purpose; "overflow: hidden" would
        // silently cut it off, which is what the test is after.
        if (/(auto|scroll)/.test(ps.overflowX) || p.classList.contains("leaflet-container")) {
          const pr = p.getBoundingClientRect();
          if (pr.right <= vw + 1 && pr.left >= -1) {
            held = true;
            break;
          }
        }
      }
      if (held || hiddenAncestor) continue;
      // Parked off-screen on purpose (closed sheets slide out of view and are invisible).
      out.push(describe(el));
      if (out.length >= 8) break;
    }
    return out;
  });
}

async function checkView(size: Size, view: string) {
  await page.waitForTimeout(250);
  const slug = view.replace(/[^a-z0-9]+/gi, "-").toLowerCase();
  await page.screenshot({ path: `${SHOTS}/${size.name}/${slug}.png` });
  expect.soft(await overflowOffenders(), `${view} at ${size.name} overflows`).toEqual([]);
}

/** Tab of the inspector: the tab strip on wide screens, the bottom bar or its sheet on phones. */
async function openInspectorTab(size: Size, name: string) {
  if (!size.phone) {
    await page.getByRole("tab", { name, exact: true }).click();
    return;
  }
  const bar = page.getByRole("navigation", { name: "Panels" });
  const direct = bar.getByRole("button", { name, exact: true });
  if ((await direct.count()) > 0) {
    // Bar buttons toggle: make sure the sheet shows this tab and not nothing.
    if ((await direct.getAttribute("aria-pressed")) !== "true") await direct.click();
    return;
  }
  await bar.getByRole("button", { name: "More", exact: true }).click();
  await page
    .getByRole("dialog", { name: "More panels" })
    .getByRole("button", { name, exact: true })
    .click();
}

async function closeInspector(size: Size) {
  if (!size.phone) return;
  const close = page.getByRole("button", { name: "Close inspector" });
  if (await close.isVisible()) await close.click();
}

for (const size of SIZES) {
  test.describe(`at ${size.name}`, () => {
    test.beforeEach(async () => {
      await page.setViewportSize({ width: size.width, height: size.height });
      await signInAsAdmin();
    });

    test("receiver, spectrum and the inspector tabs", async () => {
      await page.goto("/");
      await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
      await checkView(size, "receiver");

      for (const tab of [
        "Receiver",
        "Bookmarks",
        "Channels",
        "Scanner",
        "Recordings",
        "Decoders",
        "Weather",
        "Display",
        "Source",
      ]) {
        await openInspectorTab(size, tab);
        await checkView(size, `tab ${tab}`);
        await closeInspector(size);
      }
    });

    test("palette, settings and account menus", async () => {
      await page.goto("/");
      await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
      await page.keyboard.press("Control+k");
      await expect(page.getByRole("dialog").first()).toBeVisible();
      await checkView(size, "palette");
      await page.keyboard.press("Escape");
      await page.getByRole("button", { name: /^Settings/ }).click();
      await checkView(size, "settings menu");
      await page.keyboard.press("Escape");
      await page.getByRole("button", { name: /account/i }).click();
      await checkView(size, "account menu");
      await page.keyboard.press("Escape");
    });

    test("admin console sections", async () => {
      for (const section of ADMIN_SECTIONS) {
        await page.goto(`/admin/${section}`);
        await expect(page.getByRole("navigation", { name: "Admin sections" })).toBeVisible();
        await page.waitForLoadState("networkidle");
        await checkView(size, `admin ${section}`);
      }
      if (size.phone) {
        // The 15 sections sit behind one button on a phone.
        const nav = page.getByRole("navigation", { name: "Admin sections" });
        await nav.getByRole("button").click();
        await checkView(size, "admin sections menu");
        await nav.getByRole("link", { name: "Limits" }).click();
        await expect(page.getByRole("main", { name: "Limits" })).toBeVisible();
        await expect(nav.getByRole("link", { name: "Limits" })).toBeHidden();
      }
    });

    test("digital decoder dock", async () => {
      await page.goto("/");
      await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
      await openInspectorTab(size, "Receiver");
      await page.getByRole("combobox", { name: "Digital mode" }).selectOption({ label: "POCSAG" });
      const notice = page.getByRole("dialog", { name: "Start POCSAG" });
      await notice.waitFor({ timeout: 5_000 }).catch(() => undefined);
      if (await notice.isVisible()) {
        await notice.getByRole("switch").click();
        await notice.getByRole("button", { name: "Start POCSAG" }).click();
        await expect(notice).toBeHidden();
      }
      await closeInspector(size);
      await expect(page.getByTestId("digital-dock")).toBeVisible({ timeout: 30_000 });
      await checkView(size, "digital dock");
      // Back to analogue so the next scenarios find the device idle.
      await openInspectorTab(size, "Receiver");
      await page.getByRole("radio", { name: "WFM" }).click();
      await expect
        .poll(
          () =>
            page.evaluate(async () => {
              const res = await fetch("/api/v1/plugin-instances");
              return ((await res.json()) as { instances: unknown[] }).instances.length;
            }),
          { timeout: 30_000 },
        )
        .toBe(0);
      await closeInspector(size);
    });

    test("DAB", async () => {
      await page.goto("/");
      await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
      await openInspectorTab(size, "DAB");
      const panel = page.getByTestId("dab-panel");
      await expect(panel.getByText("Receive DAB / DAB+")).toBeVisible();
      await checkView(size, "dab idle");
      await panel.getByLabel("Block").selectOption("5C");
      await panel.getByRole("button", { name: "Start DAB…" }).click();
      await page
        .getByRole("dialog", { name: "Start DAB on 5C?" })
        .getByRole("button", { name: "Start DAB" })
        .click();
      await expect(panel.getByTestId("dab-ensemble")).toHaveText("DR Deutschland", {
        timeout: 60_000,
      });
      await panel.getByRole("button", { name: "Play Deutschlandfunk" }).click();
      await expect(panel.getByTestId("dab-dls")).toBeVisible({ timeout: 45_000 });
      await checkView(size, "dab running");
      await panel.getByRole("button", { name: /Stop DAB/ }).click();
      await expect(panel.getByRole("button", { name: "Start DAB…" })).toBeVisible({
        timeout: 30_000,
      });
      await closeInspector(size);
    });

    test("ADS-B map and table", async () => {
      let polls = 0;
      await page.route(/\/api\/v1\/plugin-instances\/[^/]+\/status$/, (route) =>
        route.fulfill({ json: fleetReply(polls++) }),
      );
      await page.route(/\/api\/v1\/adsb\/lookup\?/, (route) =>
        route.fulfill({ json: fleetLookup() }),
      );
      await page.goto("/");
      await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();
      await openInspectorTab(size, "ADS-B");
      const panel = page.getByTestId("adsb-panel");
      await expect(panel.getByText("Track aircraft on 1090 MHz")).toBeVisible();
      await checkView(size, "adsb idle");
      await panel.getByRole("button", { name: "Start ADS-B…" }).click();
      const confirm = page.getByRole("dialog", { name: "Start ADS-B on 1090 MHz?" });
      await confirm.getByLabel("Latitude").fill("51.0");
      await confirm.getByLabel("Longitude").fill("7.0");
      await checkView(size, "adsb start dialog");
      await confirm.getByRole("button", { name: "Start ADS-B" }).click();

      const view = page.getByRole("dialog", { name: "ADS-B aircraft" });
      await expect(view).toBeVisible({ timeout: 60_000 });
      const map = view.getByRole("application", { name: "Aircraft map" });
      await expect(map.locator(".leaflet-marker-icon")).toHaveCount(FLEET.length, {
        timeout: 20_000,
      });
      await checkView(size, "adsb view");

      // The details of an aircraft and the range panel.
      await view.getByTestId("adsb-row-3c64a1").click();
      await expect(view.getByTestId("adsb-details")).toBeVisible();
      await checkView(size, "adsb aircraft details");
      await view.getByRole("radio", { name: "Range" }).click();
      await checkView(size, "adsb range");
      await view.getByRole("radio", { name: "Aircraft", exact: true }).click();

      await page.unroute(/\/api\/v1\/plugin-instances\/[^/]+\/status$/);
      await page.unroute(/\/api\/v1\/adsb\/lookup\?/);
      await view.getByRole("button", { name: "Close the ADS-B view" }).click();
      await panel.getByRole("button", { name: /Stop ADS-B/ }).click();
      await expect(panel.getByRole("button", { name: "Start ADS-B…" })).toBeVisible({
        timeout: 30_000,
      });
      await closeInspector(size);
    });
  });
}

test.describe("phone bottom bar", () => {
  test.beforeEach(async () => {
    await page.setViewportSize({ width: 375, height: 812 });
    await signInAsAdmin();
  });

  test("shows a few tabs plus More, with 44 px touch targets", async () => {
    await page.goto("/");
    const bar = page.getByRole("navigation", { name: "Panels" });
    await expect(bar).toBeVisible();
    const buttons = bar.getByRole("button");
    const count = await buttons.count();
    expect(count).toBeLessThanOrEqual(5);
    for (let i = 0; i < count; i++) {
      const box = await buttons.nth(i).boundingBox();
      expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
      expect(box?.width ?? 0).toBeGreaterThanOrEqual(44);
    }
    // No label is cut off.
    const cut = await bar.evaluate(
      (nav) =>
        [...nav.querySelectorAll("span")].filter((s) => s.scrollWidth > s.clientWidth + 1).length,
    );
    expect(cut).toBe(0);

    await bar.getByRole("button", { name: "More", exact: true }).click();
    const sheet = page.getByRole("dialog", { name: "More panels" });
    await expect(sheet).toBeVisible();
    await page.screenshot({ path: `${SHOTS}/375x812/more-sheet.png` });
    expect.soft(await overflowOffenders(), "More sheet overflows").toEqual([]);
    for (const b of await sheet.getByRole("button").all()) {
      const box = await b.boundingBox();
      expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
    }
    // Pinning a panel puts it on the bar and keeps the choice.
    await sheet.getByRole("button", { name: "Pin Display to the bar" }).click();
    await page.keyboard.press("Escape");
    await expect(bar.getByRole("button", { name: "Display", exact: true })).toBeVisible();
    await page.reload();
    await expect(
      page.getByRole("navigation", { name: "Panels" }).getByRole("button", {
        name: "Display",
        exact: true,
      }),
    ).toBeVisible();
  });
});
