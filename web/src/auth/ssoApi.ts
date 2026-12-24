// The signed-in account's own single sign-on identity (`/api/v1/auth/oidc/link`).

import { HttpError, isJson, request, type FetchLike } from "../http";

export interface LinkedIdentity {
  issuer: string;
  subject: string;
  email: string | null;
  linkedAtMs: number;
  lastLoginMs: number | null;
}

export interface SsoAccount {
  /** Single sign-on is switched on. */
  enabled: boolean;
  name: string | null;
  /** The account has a password, which every change here is confirmed with. */
  hasPassword: boolean;
  /** Password sign-in is accepted. */
  localLogin: boolean;
  identities: LinkedIdentity[];
}

export interface SsoApi {
  get(signal?: AbortSignal): Promise<SsoAccount>;
  /** Start connecting; resolves to the provider URL the browser has to open. */
  connect(currentPassword: string): Promise<string>;
  disconnect(currentPassword: string): Promise<void>;
}

const PATH = "/api/v1/auth/oidc/link";

export function parseIdentity(raw: unknown): LinkedIdentity {
  const i = isJson(raw) ? raw : {};
  return {
    issuer: typeof i.issuer === "string" ? i.issuer : "",
    subject: typeof i.subject === "string" ? i.subject : "",
    email: typeof i.email === "string" ? i.email : null,
    linkedAtMs: typeof i.linked_at_ms === "number" ? i.linked_at_ms : 0,
    lastLoginMs: typeof i.last_login_ms === "number" ? i.last_login_ms : null,
  };
}

export function createSsoApi(fetchImpl?: FetchLike): SsoApi {
  return {
    async get(signal) {
      const { body } = await request("GET", PATH, { signal, fetchImpl });
      if (!isJson(body)) throw new HttpError(200, "invalid", "Unexpected reply from the server.");
      return {
        enabled: body.enabled === true,
        name: typeof body.name === "string" ? body.name : null,
        hasPassword: body.has_password === true,
        localLogin: body.local_login !== false,
        identities: Array.isArray(body.identities) ? body.identities.map(parseIdentity) : [],
      };
    },
    async connect(currentPassword) {
      const { body } = await request("POST", PATH, {
        body: { current_password: currentPassword },
        fetchImpl,
      });
      // Only a web address may be opened.
      if (!isJson(body) || typeof body.url !== "string" || !/^https?:\/\//.test(body.url)) {
        throw new HttpError(200, "invalid", "Unexpected reply from the server.");
      }
      return body.url;
    },
    async disconnect(currentPassword) {
      await request("DELETE", PATH, { body: { current_password: currentPassword }, fetchImpl });
    },
  };
}
