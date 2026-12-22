import { expect, test, type BrowserContext, type Page } from "@playwright/test";

// Browser smoke test of the band survey (ADR-0036): the admin opens the section, starts the
// survey on the first device (the request goes API -> NATS -> daemon), sees it run or wait,
// downloads the (still empty) export and stops it again. What the survey finds on air is covered
// by the unit tests; the file devices of this stack carry no transmitters worth classifying.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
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

test("the admin starts and stops a band survey and can export the map", async () => {
  await signInAsAdmin();
  await page.goto("/admin/survey");
  await expect(page.getByRole("heading", { name: "Band survey" })).toBeVisible();
  await expect(page.getByText("Not running")).toBeVisible();

  await page.getByRole("button", { name: "Start" }).click();
  // Running, or waiting because the receiver tab of this very browser was a viewer a moment ago.
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
  await expect(page.getByText(/Running|Waiting/).first()).toBeVisible();

  const csv = await page.evaluate(async () => {
    const dev = new URL(location.href).searchParams.get("dev") ?? "dev0";
    const res = await fetch(`/api/v1/admin/survey/${dev}/export?format=csv`);
    return { status: res.status, text: await res.text(), type: res.headers.get("content-type") };
  });
  expect(csv.status).toBe(200);
  expect(csv.type).toContain("text/csv");
  expect(csv.text.split("\n")[0]).toContain("freq_hz,bandwidth_hz,class");

  // The same export as JSON Lines, and the "what changed" view of the API and the console.
  const more = await page.evaluate(async () => {
    const dev = new URL(location.href).searchParams.get("dev") ?? "dev0";
    const lines = await fetch(
      `/api/v1/admin/survey/${dev}/export?format=jsonl&delimiter=semicolon`,
    );
    const changes = await fetch(`/api/v1/admin/survey/${dev}/changes?since_s=3600`);
    return {
      lines: { status: lines.status, type: lines.headers.get("content-type") },
      changes: { status: changes.status, body: await changes.json() },
    };
  });
  expect(more.lines.status).toBe(200);
  expect(more.lines.type).toContain("application/x-ndjson");
  expect(more.changes.status).toBe(200);
  expect(Array.isArray(more.changes.body.new)).toBe(true);
  expect(Array.isArray(more.changes.body.silent)).toBe(true);
  await expect(page.getByRole("heading", { name: "What changed" })).toBeVisible();

  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByRole("button", { name: "Start" })).toBeVisible();
});
