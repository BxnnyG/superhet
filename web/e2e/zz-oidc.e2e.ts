import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { expect, test, type Page } from "@playwright/test";

// Browser smoke test of the single sign-on settings form: a wrongly entered issuer cannot be
// saved silently. A tiny identity provider stub on loopback serves one discovery document (the
// real provider and the real instance on :8073 are never involved).

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const PORT = Number(process.env.E2E_PORT ?? 18073);

test.describe.configure({ mode: "serial" });

let idp: Server;
let base = "";

test.beforeAll(async () => {
  idp = createServer((req, res) => {
    const json = (body: unknown) => {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(body));
    };
    if (req.url === "/.well-known/openid-configuration") {
      json({
        issuer: base,
        authorization_endpoint: `${base}/oauth/v2/authorize`,
        token_endpoint: `${base}/oauth/v2/token`,
        jwks_uri: `${base}/oauth/v2/keys`,
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["RS256"],
      });
    } else if (req.url === "/oauth/v2/keys") {
      json({ keys: [] });
    } else {
      res.writeHead(404).end();
    }
  });
  await new Promise<void>((resolve) => idp.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${(idp.address() as AddressInfo).port}`;
});

test.afterAll(async () => {
  // The api keeps its connection to the stub alive; close() alone would wait for it forever.
  await new Promise((resolve) => {
    idp.close(resolve);
    idp.closeAllConnections();
  });
});

async function signInAsAdmin(page: Page) {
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

test("a wrong issuer is tested, corrected, refused and only saved on request", async ({ page }) => {
  await signInAsAdmin(page);
  await page.goto("/admin");
  await page
    .getByRole("navigation", { name: "Admin sections" })
    .getByText("Single sign-on")
    .click();
  const issuer = page.getByLabel("Issuer URL");
  await expect(issuer).toBeVisible();

  // "Test connection" checks what is typed, without saving, and offers the confirmed issuer.
  await issuer.fill(`${base}/oauth/v2/authorize`);
  await page.getByRole("button", { name: "Test connection" }).click();
  await expect(page.getByText(/The provider could not be used/)).toBeVisible();
  await expect(page.getByText(/different issuer on the same host/)).toBeVisible();
  await issuer.fill(base);
  await page.getByRole("button", { name: "Test connection" }).click();
  await expect(page.getByText(/The provider answered/)).toBeVisible();
  await expect(page.getByText(`${base}/oauth/v2/token`, { exact: true })).toBeVisible();
  await expect(page.getByText(`${base}/oauth/v2/keys`, { exact: true })).toBeVisible();

  // Enabled with the authorize endpoint typed as the issuer: corrected on save.
  await page.getByRole("switch", { name: "Offer single sign-on on the login page" }).click();
  await page.getByLabel("Client ID").fill("superhet");
  await page.getByLabel("Public URL of this instance").fill(`http://127.0.0.1:${PORT}`);
  await page.getByLabel("Role for everybody else").selectOption("listener");
  await issuer.fill(`${base}/oauth/v2/authorize`);
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText(/The issuer was corrected from/)).toBeVisible();
  await expect(issuer).toHaveValue(base);

  // An issuer the provider does not answer for is refused with the reason ...
  await issuer.fill(`${base}/realms/nowhere`);
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText(/cannot be used with this issuer/)).toBeVisible();
  await expect(page.getByText(/Tried .*\/realms\/nowhere\/\.well-known\/.*HTTP 404/)).toBeVisible();
  const stored = await page.request.get("/api/v1/admin/oidc");
  expect((await stored.json()).oidc.issuer).toBe(base);

  // ... and saved only after "Save anyway", with the problem shown next to it.
  await page.getByRole("button", { name: "Save anyway" }).click();
  await expect(page.getByText(/Saved, but the provider could not be used/)).toBeVisible();

  // Leave the instance without single sign-on for the other scenarios.
  await page.getByRole("switch", { name: "Offer single sign-on on the login page" }).click();
  await issuer.fill(base);
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("Single sign-on settings saved").first()).toBeVisible();
});
