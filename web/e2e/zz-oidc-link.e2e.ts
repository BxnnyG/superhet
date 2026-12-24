import { createSign, generateKeyPairSync, randomUUID } from "node:crypto";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { expect, test } from "@playwright/test";

// Connecting one's own identity in a real browser. The provider runs on `localhost`, the app on
// `127.0.0.1`: two different sites, so the browser leaves the `SameSite=Strict` session cookie
// out when the provider sends it back, as with a provider on another domain.

const SETUP_TOKEN = process.env.E2E_SETUP_TOKEN ?? "e2e-setup-token-0123456789";
const ADMIN = { username: "root", password: "admin passphrase for the smoke test" };
const PORT = Number(process.env.E2E_PORT ?? 18073);

let idp: Server;
let base = "";

const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const encode = (v: unknown) => Buffer.from(JSON.stringify(v)).toString("base64url");

function idToken(nonce: string): string {
  const now = Math.floor(Date.now() / 1000);
  const body = `${encode({ alg: "RS256", kid: "k1" })}.${encode({
    iss: base,
    sub: "e2e-subject",
    aud: "superhet",
    iat: now,
    exp: now + 300,
    nonce,
    email: "root@example.org",
    email_verified: true,
  })}`;
  return `${body}.${createSign("RSA-SHA256").update(body).sign(privateKey, "base64url")}`;
}

test.beforeAll(async () => {
  const nonces = new Map<string, string>();
  idp = createServer((req, res) => {
    const url = new URL(req.url ?? "/", base);
    const json = (body: unknown) => {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(body));
    };
    if (url.pathname === "/.well-known/openid-configuration") {
      json({
        issuer: base,
        authorization_endpoint: `${base}/authorize`,
        token_endpoint: `${base}/token`,
        jwks_uri: `${base}/keys`,
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["RS256"],
      });
    } else if (url.pathname === "/keys") {
      json({ keys: [{ ...publicKey.export({ format: "jwk" }), kid: "k1", use: "sig" }] });
    } else if (url.pathname === "/authorize") {
      // Somebody who is signed in at the provider already: straight back.
      const code = randomUUID();
      nonces.set(code, url.searchParams.get("nonce") ?? "");
      const back = new URL(url.searchParams.get("redirect_uri") ?? "");
      back.searchParams.set("code", code);
      back.searchParams.set("state", url.searchParams.get("state") ?? "");
      res.writeHead(302, { Location: back.toString() }).end();
    } else if (url.pathname === "/token") {
      let form = "";
      req.on("data", (chunk) => (form += String(chunk)));
      req.on("end", () => {
        const nonce = nonces.get(new URLSearchParams(form).get("code") ?? "") ?? "";
        json({ access_token: "access", token_type: "Bearer", id_token: idToken(nonce) });
      });
    } else {
      res.writeHead(404).end();
    }
  });
  await new Promise<void>((resolve) => idp.listen(0, "127.0.0.1", resolve));
  base = `http://localhost:${(idp.address() as AddressInfo).port}`;
});

test.afterAll(async () => {
  await new Promise((resolve) => {
    idp.close(resolve);
    idp.closeAllConnections();
  });
});

test("an account connects and disconnects its identity at a provider on another site", async ({
  page,
}) => {
  await page.goto("/");
  const setup = page.getByRole("heading", { name: "Set up Superhet" });
  const signIn = page.getByRole("heading", { name: "Sign in" });
  await expect(setup.or(signIn)).toBeVisible();
  await page.getByLabel("Username").fill(ADMIN.username);
  await page.getByLabel("Password", { exact: true }).fill(ADMIN.password);
  if (await setup.isVisible()) {
    await page.getByLabel("Confirm password").fill(ADMIN.password);
    await page.getByLabel("Setup token").fill(SETUP_TOKEN);
    await page.getByRole("button", { name: "Create account" }).click();
  } else {
    await page.getByRole("button", { name: "Sign in" }).click();
  }
  await expect(page.getByRole("region", { name: "Tuning" })).toBeVisible();

  const origin = `http://127.0.0.1:${PORT}`;
  const configure = async (enabled: boolean) => {
    const saved = await page.request.put("/api/v1/admin/oidc", {
      headers: { Origin: origin },
      data: {
        enabled,
        name: "Test ID",
        issuer: base,
        client_id: "superhet",
        public_url: origin,
        default_role: "listener",
      },
    });
    expect(saved.ok(), await saved.text()).toBe(true);
  };
  await configure(true);
  await page.reload();

  const open = async () => {
    await page.getByRole("button", { name: /^Account menu/ }).click();
    await page.getByRole("button", { name: "Single sign-on", exact: true }).click();
    return page.getByRole("dialog", { name: "Single sign-on" });
  };
  let dialog = await open();
  await dialog.getByLabel("Current password").fill(ADMIN.password);
  await dialog.getByRole("button", { name: "Connect to Test ID" }).click();
  await expect(page.getByText("Single sign-on connected")).toBeVisible();
  await expect(page).toHaveURL(`${origin}/`);

  dialog = await open();
  await expect(dialog.getByText("root@example.org")).toBeVisible();
  // Usable on a phone: the dialog fits and nothing scrolls sideways.
  await page.setViewportSize({ width: 375, height: 700 });
  const box = await dialog.boundingBox();
  expect(box && box.x >= 0 && box.x + box.width <= 375).toBe(true);
  await dialog.getByLabel("Current password").fill(ADMIN.password);
  await dialog.getByRole("button", { name: "Disconnect" }).click();
  await expect(dialog.getByRole("button", { name: "Connect to Test ID" })).toBeVisible();

  // Leave the instance without single sign-on for the other scenarios.
  await configure(false);
});
