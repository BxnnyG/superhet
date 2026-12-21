import { expect, test, type BrowserContext, type Page } from "@playwright/test";

// Browser smoke test of "About and updates" (ADR-0037). The stack (scripts/e2e-stack.sh) points
// the update check at a mocked GitHub (scripts/e2e-mock-releases.py) and the updater at the real
// superhet-updater with a stand-in `docker`, so the whole flow runs: check, release notes,
// backup, download and checksum, pull, up. The mocked release 9.9.9 is never actually started, so
// the page ends in "restarting" and the test stops there (the confirmation of the new version is
// covered by the hook's unit test).

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };

test.describe.configure({ mode: "serial" });

let admin: BrowserContext;
let page: Page;

test.beforeAll(async ({ browser }) => {
  admin = await browser.newContext();
  page = await admin.newPage();
});

test.afterAll(async () => {
  await admin.close();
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

test("the public version endpoint tells the version and nothing else", async ({ request }) => {
  const res = await request.get("/api/v1/version");
  expect(res.status()).toBe(200);
  const body = (await res.json()) as Record<string, unknown>;
  expect(Object.keys(body)).toEqual(["version"]);
  expect(typeof body.version).toBe("string");
  // Everything else needs an admin session.
  expect((await request.get("/api/v1/admin/updates")).status()).toBe(401);
});

test("the settings menu shows the version", async () => {
  await signInAsAdmin();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  await expect(dialog.getByTestId("app-version")).toContainText("Superhet 0.1.0");
});

test("About and updates finds the mocked release and shows safe notes", async () => {
  await page.goto("/admin/updates");
  await expect(page.getByTestId("about-version")).toContainText("0.1.0");
  await expect(page.getByTestId("about-sha")).toBeVisible();
  await page.getByRole("button", { name: "Check now" }).click();
  const card = page.getByTestId("update-available");
  await expect(card).toBeVisible();
  await expect(page.getByText("Update available: 9.9.9")).toBeVisible();
  // Markdown-lite: bold and the safe link are elements, markup and a javascript: link are text.
  await expect(card.locator("strong", { hasText: "Faster" })).toBeVisible();
  await expect(card.getByRole("link", { name: "the changelog" })).toHaveAttribute(
    "href",
    "https://github.com/BxnnyG/superhet/releases",
  );
  await expect(card.getByRole("link", { name: "bad link" })).toHaveCount(0);
  await expect(card.locator("img, script")).toHaveCount(0);
  await expect(card).toContainText("<script>window.__pwned=1</script>");
  expect(await page.evaluate(() => (window as { __pwned?: number }).__pwned)).toBeUndefined();
  // The admin console navigation carries the badge.
  await expect(page.getByRole("navigation", { name: "Admin sections" })).toContainText("Update");
});

test("the update runs through backup, download, pull and restart", async () => {
  await page.getByRole("button", { name: /Update to 9\.9\.9/ }).click();
  await page.getByRole("button", { name: "Back up and update" }).click();
  const progress = page.getByTestId("update-progress");
  await expect(progress).toBeVisible();
  await expect(page.getByTestId("update-log")).toContainText("compose.yaml checksum verified", {
    timeout: 30_000,
  });
  await expect(page.getByTestId("update-log")).toContainText("superhet-api Pulled", {
    timeout: 30_000,
  });
  await expect(page.getByTestId("update-log")).toContainText("SUPERHET_TAG pinned to 9.9.9");
  // The job succeeded, but the api still reports the old version: the page waits for the restart.
  await expect(progress).toContainText("restarting with the new version", { timeout: 30_000 });
  // Secrets of .env never reach the log.
  await expect(page.getByTestId("update-log")).not.toContainText("e2e-not-a-secret-pw");
});

test("the update left an audit trail", async () => {
  const res = await page.request.get("/api/v1/admin/audit?limit=100");
  expect(res.status()).toBe(200);
  const text = await res.text();
  expect(text).toContain("system.update_start");
  expect(text).toContain("9.9.9");
});

test("only the offered version is accepted", async () => {
  const res = await page.request.post("/api/v1/admin/updates/apply", {
    data: { version: "1.2.3" },
    headers: { Origin: page.url().split("/").slice(0, 3).join("/") },
  });
  expect(res.status()).toBe(409);
  expect(((await res.json()) as { error: string }).error).toBe("not_offered");
});
