import { expect, test } from "@playwright/test";

// The web UI says when it stops receiving: one banner with cause and duration, a red device dot,
// and both go away by themselves. The outage is made in the browser (frames of the spectrum
// socket are swallowed, /readyz is answered for the server); the recovery of the device daemon
// is covered by the Rust tests of superhet-sdrd.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };

test("frames stop, one banner says so, and it goes when they return", async ({ page }) => {
  let swallow = false;
  let readyz: string | null = null;
  await page.routeWebSocket(/\/ws\/spectrum/, (socket) => {
    const server = socket.connectToServer();
    server.onMessage((message) => {
      if (!swallow) socket.send(message);
    });
  });
  await page.route("**/readyz", (route) =>
    readyz === null ? route.continue() : route.fulfill({ status: 503, body: readyz }),
  );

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

  const banner = page.getByTestId("outage-banner");
  const dot = page.getByRole("banner").getByRole("status").first();
  await expect(dot).toHaveAttribute("aria-label", "Connected");
  await page.waitForTimeout(7_000);
  await expect(banner).toHaveCount(0);

  swallow = true;
  await expect(banner).toContainText("No spectrum data is arriving", { timeout: 20_000 });
  await expect(banner).toContainText(/for \d+ s/);
  await expect(banner).toHaveCount(1);
  await expect(dot).toHaveAttribute("aria-label", "No signal");

  swallow = false;
  await expect(banner).toHaveCount(0, { timeout: 30_000 });
  await expect(dot).toHaveAttribute("aria-label", "Connected");

  readyz = "not ready: database";
  await expect(banner).toContainText("The database is not reachable", { timeout: 20_000 });
  await expect(dot).toHaveAttribute("aria-label", "Connected");
  readyz = null;
  await expect(banner).toHaveCount(0, { timeout: 10_000 });
});
