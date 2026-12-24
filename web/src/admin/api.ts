// Typed client for /api/v1/admin/* and /api/v1/me/sessions (docs/api-users.md, docs/api-audit.md)
// with runtime validation of every reply.

import type { Role } from "../auth/api";
import { isRole } from "../auth/api";
import { parseIdentity, type LinkedIdentity } from "../auth/ssoApi";
import { request, isJson, HttpError, type FetchLike, type Json } from "../http";
import { parseClientInfo, type ClientInfo } from "./clientInfo";
import { parseReportedClient, type ReportedClient } from "./clientReport";

// ---------- models ----------

export interface UserIdentity extends LinkedIdentity {
  id: number;
}

export interface User {
  id: number;
  username: string;
  role: Role;
  disabled: boolean;
  mustChangePassword: boolean;
  createdAtMs: number;
  lastLoginMs: number | null;
  /** Live sessions of the account. */
  sessions: number;
  /** Contact address; links a single sign-on login to the account when the admin allows it. */
  email: string | null;
  /** The account is linked to a single sign-on identity. */
  oidc: boolean;
  identities: UserIdentity[];
}

export type InviteState = "open" | "used" | "expired" | "revoked";

export interface Invite {
  id: number;
  role: Role;
  note: string;
  createdBy: string;
  createdAtMs: number;
  expiresAtMs: number;
  state: InviteState;
  usedBy: string | null;
}

export interface CreatedInvite {
  invite: Invite;
  /** The secret token; shown once. */
  token: string;
  /** `/invite/<token>`; prefix it with the origin to get the link. */
  path: string;
}

export interface SessionConnection {
  kind: string;
  device: string;
  sinceMs: number;
}

export interface SessionVfo {
  device: string;
  id: number;
  freqHz: number;
  mode: string;
  status: string;
}

export interface LiveSession {
  /** `u.<hex>` for accounts, `g.<id>` for guests. */
  sid: string;
  kind: "user" | "guest";
  userId: number | null;
  username: string | null;
  role: Role;
  /** Client address (behind a trusted proxy the forwarded one, else the peer). */
  ip: string | null;
  userAgent: string | null;
  /** Peer address, address type, reverse DNS, GeoIP and parsed browser. */
  client: ClientInfo;
  /** What the browser reported about itself (unverified); null when nothing was reported. */
  reported: ReportedClient | null;
  createdAtMs: number;
  lastSeenMs: number | null;
  /** Guests only: seconds without a request. */
  idleSecs: number | null;
  connections: SessionConnection[];
  vfos: SessionVfo[];
}

export interface MySession {
  sid: string;
  ip: string | null;
  userAgent: string | null;
  client: ClientInfo;
  createdAtMs: number;
  lastSeenMs: number;
  current: boolean;
}

export type BanState = "active" | "expired" | "lifted";

export interface Ban {
  id: number;
  /** CIDR text, e.g. `203.0.113.7/32`. */
  network: string;
  reason: string | null;
  state: BanState;
  createdAtMs: number;
  createdBy: string;
  /** Deadline; null = permanent. */
  expiresAtMs: number | null;
  liftedAtMs: number | null;
  liftedBy: string | null;
}

/** What to ban: a network typed by the admin, or a live session (its exact address). */
export interface BanRequest {
  target: { network: string } | { session: string };
  reason?: string;
  /** Absent = permanent. */
  expiresInMinutes?: number;
  /** End matching sessions at once (server default: true). */
  kick?: boolean;
}

export type Outcome = "ok" | "denied" | "error";
export type ActorKind = "user" | "guest" | "system";

export interface AuditEvent {
  id: number;
  tsMs: number;
  actorKind: ActorKind;
  actorId: string | null;
  actorName: string | null;
  role: Role | null;
  ip: string | null;
  userAgent: string | null;
  client: ClientInfo;
  /** `session.client_report` events: what the browser reported (unverified). */
  reported: ReportedClient | null;
  action: string;
  target: string | null;
  outcome: Outcome;
  details: Json;
}

/** Filters of `GET /api/v1/admin/audit` (all optional). */
export interface AuditFilter {
  fromMs?: number;
  toMs?: number;
  actorKind?: ActorKind;
  actor?: string;
  role?: Role;
  action?: string;
  outcome?: Outcome;
  ip?: string;
  target?: string;
}

export interface AuditPage {
  events: AuditEvent[];
  /** Cursor for the next (older) page; null on the last page. */
  nextBeforeId: number | null;
}

export type ExportFormat = "csv" | "json";

export interface GuestPolicy {
  enabled: boolean;
  maxGuests: number;
  maxGuestsPerIp: number;
  maxVfosPerGuest: number;
  allowedModes: string[];
  freqMinHz: number | null;
  freqMaxHz: number | null;
  idleTimeoutSecs: number;
  onlyWithoutLock: boolean;
  showDecoderEvents: boolean;
  privacyText: string;
}

export type IpMode = "full" | "truncated" | "none";

export interface AuditSettings {
  retentionUserDays: number;
  retentionGuestDays: number;
  ipModeUser: IpMode;
  ipModeGuest: IpMode;
}

export interface AuditStats {
  count: number;
  oldestMs: number | null;
  bytes: number;
}

export interface Limits {
  listenerMaxVfos: number;
  operatorMaxVfos: number;
}

/** Who may use one device (ADR-0023). Admins always may; guests count as listeners. */
export interface DevicePolicy {
  device: string;
  /** Lowest role that may see and listen. */
  viewRole: Role;
  /** Lowest role that may tune, open receivers, lock, load profiles and run plugins. */
  controlRole: Role;
  guestsVisible: boolean;
  /** When not empty: only these accounts (and admins), no guests. */
  allowedUsers: number[];
}

/** The policy of a device nobody has restricted: today's open behaviour. */
export const openPolicy = (device: string): DevicePolicy => ({
  device,
  viewRole: "listener",
  controlRole: "listener",
  guestsVisible: true,
  allowedUsers: [],
});

export type ShareFeature = "waterfall" | "audio" | "decoder_events" | "plugin_audio";
export const SHARE_FEATURES: readonly ShareFeature[] = [
  "waterfall",
  "audio",
  "decoder_events",
  "plugin_audio",
];
export type ShareStatus = "active" | "expired" | "revoked";

/** A public receiver share link (ADR-0029). The token itself is only known at creation. */
export interface ShareLink {
  id: number;
  tokenHint: string;
  label: string;
  title: string;
  description: string;
  location: string;
  device: string;
  tuning: "follow" | "fixed";
  freqHz: number | null;
  mode: string | null;
  tuneMinHz: number | null;
  tuneMaxHz: number | null;
  features: ShareFeature[];
  maxListeners: number;
  embedOrigins: string[];
  expiresAtMs: number | null;
  revokedAtMs: number | null;
  createdAtMs: number;
  createdBy: string | null;
  status: ShareStatus;
  listeners: number;
}

/** What an admin edits. */
export interface ShareLinkInput {
  label: string;
  title: string;
  description: string;
  location: string;
  device: string;
  tuning: "follow" | "fixed";
  freqHz: number | null;
  mode: string | null;
  tuneMinHz: number | null;
  tuneMaxHz: number | null;
  features: ShareFeature[];
  maxListeners: number;
  embedOrigins: string[];
  expiresAtMs: number | null;
}

// ---------- parsing ----------

function bad(what: string): never {
  throw new HttpError(0, "invalid_reply", `Unexpected reply from the server (${what}).`);
}

const str = (v: unknown, fallback = ""): string => (typeof v === "string" ? v : fallback);
const strOrNull = (v: unknown): string | null => (typeof v === "string" ? v : null);
const num = (v: unknown, fallback = 0): number =>
  typeof v === "number" && Number.isFinite(v) ? v : fallback;
const numOrNull = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

export function parseUser(raw: unknown): User {
  if (!isJson(raw) || typeof raw.id !== "number" || !isRole(raw.role)) return bad("user");
  return {
    id: raw.id,
    username: str(raw.username),
    role: raw.role,
    disabled: raw.disabled === true,
    mustChangePassword: raw.must_change_password === true,
    createdAtMs: num(raw.created_at_ms),
    lastLoginMs: numOrNull(raw.last_login_ms),
    sessions: num(raw.sessions),
    email: strOrNull(raw.email),
    oidc: raw.oidc === true,
    identities: list(raw.identities).map((i) => ({
      ...parseIdentity(i),
      id: isJson(i) ? num(i.id) : 0,
    })),
  };
}

const INVITE_STATES: readonly InviteState[] = ["open", "used", "expired", "revoked"];

export function parseInvite(raw: unknown): Invite {
  if (!isJson(raw) || typeof raw.id !== "number" || !isRole(raw.role)) return bad("invite");
  const state = INVITE_STATES.find((s) => s === raw.state) ?? "expired";
  const who = (v: unknown): string | null =>
    typeof v === "string" ? v : typeof v === "number" ? String(v) : null;
  return {
    id: raw.id,
    role: raw.role,
    note: str(raw.note),
    createdBy: who(raw.created_by) ?? "",
    createdAtMs: num(raw.created_at_ms),
    expiresAtMs: num(raw.expires_at_ms),
    state,
    usedBy: who(raw.used_by),
  };
}

export function parseLiveSession(raw: unknown): LiveSession {
  if (!isJson(raw) || typeof raw.sid !== "string") return bad("session");
  const kind = raw.kind === "guest" ? "guest" : "user";
  return {
    sid: raw.sid,
    kind,
    userId: numOrNull(raw.user_id),
    username: strOrNull(raw.username),
    role: isRole(raw.role) ? raw.role : "listener",
    ip: strOrNull(raw.ip),
    userAgent: strOrNull(raw.user_agent),
    client: parseClientInfo(raw),
    reported: parseReportedClient(raw.client_report),
    createdAtMs: num(raw.created_at_ms),
    lastSeenMs: numOrNull(raw.last_seen_ms),
    idleSecs: numOrNull(raw.idle_secs),
    connections: list(raw.connections).flatMap((c) =>
      isJson(c) ? [{ kind: str(c.kind), device: str(c.device), sinceMs: num(c.since_ms) }] : [],
    ),
    vfos: list(raw.vfos).flatMap((v) =>
      isJson(v)
        ? [
            {
              device: str(v.device),
              id: num(v.id),
              freqHz: num(v.freq_hz),
              mode: str(v.mode),
              status: str(v.status),
            },
          ]
        : [],
    ),
  };
}

export function parseBan(raw: unknown): Ban {
  if (!isJson(raw)) return bad("ban");
  const state = raw.state;
  return {
    id: num(raw.id),
    network: str(raw.network),
    reason: strOrNull(raw.reason),
    state: state === "expired" || state === "lifted" ? state : "active",
    createdAtMs: num(raw.created_at_ms),
    createdBy: str(raw.created_by),
    expiresAtMs: numOrNull(raw.expires_at_ms),
    liftedAtMs: numOrNull(raw.lifted_at_ms),
    liftedBy: strOrNull(raw.lifted_by),
  };
}

export function parseMySession(raw: unknown): MySession {
  if (!isJson(raw) || typeof raw.sid !== "string") return bad("session");
  return {
    sid: raw.sid,
    ip: strOrNull(raw.ip),
    userAgent: strOrNull(raw.user_agent),
    client: parseClientInfo(raw),
    createdAtMs: num(raw.created_at_ms),
    lastSeenMs: num(raw.last_seen_ms),
    current: raw.current === true,
  };
}

const OUTCOMES: readonly Outcome[] = ["ok", "denied", "error"];
const ACTOR_KINDS: readonly ActorKind[] = ["user", "guest", "system"];

export function parseAuditEvent(raw: unknown): AuditEvent {
  if (!isJson(raw) || typeof raw.id !== "number") return bad("audit event");
  return {
    id: raw.id,
    tsMs: num(raw.ts_ms),
    actorKind: ACTOR_KINDS.find((k) => k === raw.actor_kind) ?? "system",
    actorId: strOrNull(raw.actor_id),
    actorName: strOrNull(raw.actor_name),
    role: isRole(raw.role) ? raw.role : null,
    ip: strOrNull(raw.ip),
    userAgent: strOrNull(raw.user_agent),
    client: parseClientInfo(raw),
    reported: isJson(raw.details) ? parseReportedClient(raw.details.client) : null,
    action: str(raw.action),
    target: strOrNull(raw.target),
    outcome: OUTCOMES.find((o) => o === raw.outcome) ?? "ok",
    details: isJson(raw.details) ? raw.details : {},
  };
}

export function parseAuditPage(raw: unknown): AuditPage {
  if (!isJson(raw)) return bad("audit page");
  return {
    events: list(raw.events).map(parseAuditEvent),
    nextBeforeId: numOrNull(raw.next_before_id),
  };
}

export const ALL_MODES = ["wfm", "nfm", "am", "usb", "lsb", "cw"] as const;

export const DEFAULT_GUEST_POLICY: GuestPolicy = {
  enabled: false,
  maxGuests: 5,
  maxGuestsPerIp: 2,
  maxVfosPerGuest: 1,
  allowedModes: ["wfm", "nfm", "am"],
  freqMinHz: null,
  freqMaxHz: null,
  idleTimeoutSecs: 600,
  onlyWithoutLock: false,
  showDecoderEvents: false,
  privacyText: "",
};

export function parseGuestPolicy(raw: unknown): GuestPolicy {
  const p = isJson(raw) && isJson(raw.guest_policy) ? raw.guest_policy : null;
  if (!p) return bad("guest policy");
  const d = DEFAULT_GUEST_POLICY;
  return {
    enabled: p.enabled === true,
    maxGuests: num(p.max_guests, d.maxGuests),
    maxGuestsPerIp: num(p.max_guests_per_ip, d.maxGuestsPerIp),
    maxVfosPerGuest: num(p.max_vfos_per_guest, d.maxVfosPerGuest),
    allowedModes: list(p.allowed_modes).filter((m): m is string => typeof m === "string"),
    freqMinHz: numOrNull(p.freq_min_hz),
    freqMaxHz: numOrNull(p.freq_max_hz),
    idleTimeoutSecs: num(p.idle_timeout_secs, d.idleTimeoutSecs),
    onlyWithoutLock: p.only_without_lock === true,
    showDecoderEvents: p.show_decoder_events === true,
    privacyText: str(p.privacy_text),
  };
}

export function guestPolicyBody(p: GuestPolicy): Json {
  return {
    enabled: p.enabled,
    max_guests: p.maxGuests,
    max_guests_per_ip: p.maxGuestsPerIp,
    max_vfos_per_guest: p.maxVfosPerGuest,
    allowed_modes: p.allowedModes,
    freq_min_hz: p.freqMinHz,
    freq_max_hz: p.freqMaxHz,
    idle_timeout_secs: p.idleTimeoutSecs,
    only_without_lock: p.onlyWithoutLock,
    show_decoder_events: p.showDecoderEvents,
    privacy_text: p.privacyText,
  };
}

/** Single sign-on (OpenID Connect) settings; the client secret is never part of it. */
export interface OidcSettings {
  enabled: boolean;
  name: string;
  issuer: string;
  clientId: string;
  publicUrl: string;
  scopes: string[];
  groupsClaim: string;
  usernameClaim: string;
  adminGroups: string[];
  operatorGroups: string[];
  listenerGroups: string[];
  /** ID token audiences accepted besides the client id. */
  trustedAudiences: string[];
  /** Accept further audiences when azp is this client (ZITADEL project ids). */
  acceptAudiencesWithAzp: boolean;
  /** "" (refuse users no group matches), "listener", "operator" or "admin". */
  defaultRole: "" | Role;
  autoProvision: boolean;
  linkByEmail: boolean;
  syncRoles: boolean;
  localLogin: boolean;
  /** Signing out of Superhet also ends the session at the provider (when it supports that). */
  rpLogout: boolean;
  /** Accept the provider's back-channel logout requests. */
  backchannelLogout: boolean;
}

export interface OidcView {
  settings: OidcSettings;
  /** "env": set through SUPERHET_OIDC_* and read-only here. */
  source: "env" | "database";
  /** To register at the provider; null until the public URL is set. */
  redirectUrl: string | null;
  /** To register as post-logout redirect URI; null until the public URL is set. */
  postLogoutUrl: string | null;
  /** To register as back-channel logout URL; null until the public URL is set. */
  backchannelUrl: string | null;
  clientSecretSet: boolean;
  oidcAdminExists: boolean;
  /** Password logins are accepted right now. */
  localLoginActive: boolean;
  keepLocalLogin: boolean;
  /** The last time the provider could not be reached while somebody signed in (admins only). */
  lastError: OidcLastError | null;
  /** Why the last sign-in through the provider was refused (admins only). */
  lastRefusal: OidcLastRefusal | null;
  /** Discovery run right after a save of an enabled configuration (only in the save answer). */
  discovery: OidcTestResult | null;
  /** The issuer as entered when the server corrected it on save (only in the save answer). */
  normalizedFrom: string | null;
}

/** The endpoints a provider advertised in its discovery document. */
export interface OidcEndpoints {
  authorization: string;
  token: string | null;
  jwks: string;
  userinfo: string | null;
  endSession: string | null;
}

export interface OidcLastError {
  /** Unix seconds. */
  at: number;
  issuer: string;
  /** The discovery URL that was requested. */
  url: string | null;
  /** The provider's HTTP status, if it answered. */
  status: number | null;
  message: string;
}

export interface OidcLastRefusal {
  /** Unix seconds. */
  at: number;
  /** The code the login page got (`no_role`, `no_account`, `token_invalid`, ...). */
  code: string;
  /** The cause and what can be changed about it. */
  message: string;
  /** Names of the claims about the user the provider sent. */
  claims: string[];
  /** What the request to link this identity names; the server ignores anything else. */
  id: string;
  /** Who was refused, when an admin can link them to an account (`no_account`). */
  identity: RefusedIdentity | null;
}

export interface RefusedIdentity {
  issuer: string;
  subject: string;
  name: string | null;
  email: string | null;
  emailVerified: boolean;
}

export interface OidcTestResult {
  ok: boolean;
  issuer: string | null;
  error: string | null;
  /** The provider advertises an end session endpoint (RP-initiated logout). */
  endSession: boolean;
  /** The provider's HTTP status for the discovery request, if it answered. */
  status: number | null;
  /** The discovery URL that was requested. */
  url: string | null;
  /** Explanation when the issuer looks like an endpoint URL. */
  hint: string | null;
  /** An issuer the provider's own document confirmed; offered, never applied. */
  suggestedIssuer: string | null;
  /** What the provider advertised (a working discovery only). */
  endpoints: OidcEndpoints | null;
  /** Audiences an ID token may carry: the client ID and the configured extra ones. */
  audiences: string[];
}

export const DEFAULT_OIDC_SETTINGS: OidcSettings = {
  enabled: false,
  name: "Single sign-on",
  issuer: "",
  clientId: "",
  publicUrl: "",
  scopes: ["email", "profile"],
  groupsClaim: "groups",
  usernameClaim: "preferred_username",
  adminGroups: [],
  operatorGroups: [],
  listenerGroups: [],
  trustedAudiences: [],
  acceptAudiencesWithAzp: false,
  defaultRole: "",
  autoProvision: false,
  linkByEmail: false,
  syncRoles: true,
  localLogin: true,
  rpLogout: true,
  backchannelLogout: true,
};

const strList = (v: unknown): string[] => list(v).filter((x): x is string => typeof x === "string");

export function parseOidcView(raw: unknown): OidcView {
  const o = isJson(raw) && isJson(raw.oidc) ? raw.oidc : null;
  if (!isJson(raw) || !o) return bad("oidc settings");
  const d = DEFAULT_OIDC_SETTINGS;
  const role = ["admin", "operator", "listener"].find((r) => r === o.default_role);
  return {
    settings: {
      enabled: o.enabled === true,
      name: str(o.name, d.name),
      issuer: str(o.issuer),
      clientId: str(o.client_id),
      publicUrl: str(o.public_url),
      scopes: strList(o.scopes),
      groupsClaim: str(o.groups_claim, d.groupsClaim),
      usernameClaim: str(o.username_claim, d.usernameClaim),
      adminGroups: strList(o.admin_groups),
      operatorGroups: strList(o.operator_groups),
      listenerGroups: strList(o.listener_groups),
      trustedAudiences: strList(o.trusted_audiences),
      acceptAudiencesWithAzp: o.accept_audiences_with_azp === true,
      defaultRole: (role as Role | undefined) ?? "",
      autoProvision: o.auto_provision === true,
      linkByEmail: o.link_by_email === true,
      syncRoles: o.sync_roles !== false,
      localLogin: o.local_login !== false,
      rpLogout: o.rp_logout !== false,
      backchannelLogout: o.backchannel_logout !== false,
    },
    source: raw.source === "env" ? "env" : "database",
    redirectUrl: strOrNull(raw.redirect_url),
    postLogoutUrl: strOrNull(raw.post_logout_url),
    backchannelUrl: strOrNull(raw.backchannel_url),
    clientSecretSet: raw.client_secret_set === true,
    oidcAdminExists: raw.oidc_admin_exists === true,
    localLoginActive: raw.local_login_active !== false,
    keepLocalLogin: raw.keep_local_login === true,
    lastError: parseOidcLastError(raw.last_error),
    lastRefusal: parseOidcLastRefusal(raw.last_refusal),
    discovery: isJson(raw.discovery) ? parseOidcTest(raw.discovery) : null,
    normalizedFrom: strOrNull(raw.normalized_from),
  };
}

function parseOidcLastError(raw: unknown): OidcLastError | null {
  if (!isJson(raw)) return null;
  return {
    at: num(raw.at),
    issuer: str(raw.issuer),
    url: strOrNull(raw.url),
    status: typeof raw.status === "number" ? raw.status : null,
    message: str(raw.message),
  };
}

function parseOidcLastRefusal(raw: unknown): OidcLastRefusal | null {
  if (!isJson(raw)) return null;
  return {
    at: num(raw.at),
    code: str(raw.code),
    message: str(raw.message),
    claims: strList(raw.claims),
    id: str(raw.id),
    identity: isJson(raw.identity)
      ? {
          issuer: str(raw.identity.issuer),
          subject: str(raw.identity.subject),
          name: strOrNull(raw.identity.name),
          email: strOrNull(raw.identity.email),
          emailVerified: raw.identity.email_verified === true,
        }
      : null,
  };
}

export function oidcSettingsBody(s: OidcSettings): Json {
  return {
    enabled: s.enabled,
    name: s.name.trim(),
    issuer: s.issuer.trim(),
    client_id: s.clientId.trim(),
    public_url: s.publicUrl.trim(),
    scopes: s.scopes,
    groups_claim: s.groupsClaim.trim(),
    username_claim: s.usernameClaim.trim(),
    admin_groups: s.adminGroups,
    operator_groups: s.operatorGroups,
    listener_groups: s.listenerGroups,
    trusted_audiences: s.trustedAudiences,
    accept_audiences_with_azp: s.acceptAudiencesWithAzp,
    default_role: s.defaultRole,
    auto_provision: s.autoProvision,
    link_by_email: s.linkByEmail,
    sync_roles: s.syncRoles,
    local_login: s.localLogin,
    rp_logout: s.rpLogout,
    backchannel_logout: s.backchannelLogout,
  };
}

export function parseOidcTest(raw: unknown): OidcTestResult {
  if (!isJson(raw)) return bad("oidc test");
  return {
    ok: raw.ok === true,
    issuer: strOrNull(raw.issuer),
    error: strOrNull(raw.error),
    endSession: raw.end_session === true,
    status: typeof raw.status === "number" ? raw.status : null,
    url: strOrNull(raw.url),
    hint: strOrNull(raw.hint),
    suggestedIssuer: strOrNull(raw.suggested_issuer),
    endpoints: isJson(raw.endpoints)
      ? {
          authorization: str(raw.endpoints.authorization),
          token: strOrNull(raw.endpoints.token),
          jwks: str(raw.endpoints.jwks),
          userinfo: strOrNull(raw.endpoints.userinfo),
          endSession: strOrNull(raw.endpoints.end_session),
        }
      : null,
    audiences: strList(raw.audiences),
  };
}

export type CollectScope = "off" | "users" | "all";
export const COLLECT_SCOPES: readonly CollectScope[] = ["off", "users", "all"];

/** Whose browsers report device details, and whether they also look up their public address. */
export interface ClientReportPolicy {
  collect: CollectScope;
  askPublicIp: boolean;
  publicIpService: string;
}

export const DEFAULT_PUBLIC_IP_SERVICE = "https://api.ipify.org?format=json";

export const DEFAULT_CLIENT_REPORT_POLICY: ClientReportPolicy = {
  collect: "off",
  askPublicIp: false,
  publicIpService: DEFAULT_PUBLIC_IP_SERVICE,
};

export function parseClientReportPolicy(raw: unknown): ClientReportPolicy {
  const p = isJson(raw) && isJson(raw.client_report) ? raw.client_report : null;
  if (!p) return bad("client report policy");
  return {
    collect: COLLECT_SCOPES.find((c) => c === p.collect) ?? "off",
    askPublicIp: p.ask_public_ip === true,
    publicIpService: str(p.public_ip_service, DEFAULT_PUBLIC_IP_SERVICE),
  };
}

export function clientReportPolicyBody(p: ClientReportPolicy): Json {
  return {
    collect: p.collect,
    ask_public_ip: p.askPublicIp,
    public_ip_service: p.publicIpService,
  };
}

const IP_MODES: readonly IpMode[] = ["full", "truncated", "none"];

export function parseAuditSettings(raw: unknown): {
  settings: AuditSettings;
  stats: AuditStats | null;
} {
  const s = isJson(raw) && isJson(raw.audit_settings) ? raw.audit_settings : null;
  if (!s) return bad("audit settings");
  const st = isJson(raw) && isJson(raw.stats) ? raw.stats : null;
  return {
    settings: {
      retentionUserDays: num(s.retention_user_days, 90),
      retentionGuestDays: num(s.retention_guest_days, 7),
      ipModeUser: IP_MODES.find((m) => m === s.ip_mode_user) ?? "full",
      ipModeGuest: IP_MODES.find((m) => m === s.ip_mode_guest) ?? "truncated",
    },
    stats: st
      ? { count: num(st.count), oldestMs: numOrNull(st.oldest_ms), bytes: num(st.bytes) }
      : null,
  };
}

export function auditSettingsBody(s: AuditSettings): Json {
  return {
    retention_user_days: s.retentionUserDays,
    retention_guest_days: s.retentionGuestDays,
    ip_mode_user: s.ipModeUser,
    ip_mode_guest: s.ipModeGuest,
  };
}

export function parseLimits(raw: unknown): Limits {
  const l = isJson(raw) && isJson(raw.limits) ? raw.limits : null;
  if (!l) return bad("limits");
  return {
    listenerMaxVfos: num(l.listener_max_vfos, 4),
    operatorMaxVfos: num(l.operator_max_vfos),
  };
}

export function parseShareLink(raw: unknown): ShareLink {
  if (!isJson(raw) || typeof raw.id !== "number") return bad("share link");
  const status: ShareStatus =
    raw.status === "expired" || raw.status === "revoked" ? raw.status : "active";
  return {
    id: raw.id,
    tokenHint: str(raw.token_hint),
    label: str(raw.label),
    title: str(raw.title),
    description: str(raw.description),
    location: str(raw.location),
    device: str(raw.device),
    tuning: raw.tuning === "fixed" ? "fixed" : "follow",
    freqHz: numOrNull(raw.freq_hz),
    mode: strOrNull(raw.mode),
    tuneMinHz: numOrNull(raw.tune_min_hz),
    tuneMaxHz: numOrNull(raw.tune_max_hz),
    features: strList(raw.features).filter((f): f is ShareFeature =>
      (SHARE_FEATURES as readonly string[]).includes(f),
    ),
    maxListeners: num(raw.max_listeners, 5),
    embedOrigins: strList(raw.embed_origins),
    expiresAtMs: numOrNull(raw.expires_at_ms),
    revokedAtMs: numOrNull(raw.revoked_at_ms),
    createdAtMs: num(raw.created_at_ms),
    createdBy: strOrNull(raw.created_by),
    status,
    listeners: num(raw.listeners),
  };
}

export function shareLinkBody(i: ShareLinkInput): Json {
  return {
    label: i.label,
    title: i.title,
    description: i.description,
    location: i.location,
    device: i.device,
    tuning: i.tuning,
    ...(i.tuning === "fixed"
      ? {
          freq_hz: i.freqHz,
          mode: i.mode,
          ...(i.tuneMinHz !== null && i.tuneMaxHz !== null
            ? { tune_min_hz: i.tuneMinHz, tune_max_hz: i.tuneMaxHz }
            : {}),
        }
      : {}),
    features: i.features,
    max_listeners: i.maxListeners,
    embed_origins: i.embedOrigins,
    expires_at_ms: i.expiresAtMs,
  };
}

export function parseDevicePolicy(raw: unknown): DevicePolicy {
  if (!isJson(raw) || typeof raw.device !== "string") return bad("device policy");
  return {
    device: raw.device,
    viewRole: isRole(raw.view_role) ? raw.view_role : "listener",
    controlRole: isRole(raw.control_role) ? raw.control_role : "listener",
    guestsVisible: raw.guests_visible !== false,
    allowedUsers: list(raw.allowed_users).filter((v): v is number => typeof v === "number"),
  };
}

export function devicePolicyBody(p: DevicePolicy): Json {
  return {
    view_role: p.viewRole,
    control_role: p.controlRole,
    guests_visible: p.guestsVisible,
    allowed_users: p.allowedUsers,
  };
}

// ---------- queries ----------

/** Query string of the audit filters (also used by the export link). */
export function auditQuery(
  f: AuditFilter,
  extra: Record<string, string | number | undefined> = {},
): string {
  const q = new URLSearchParams();
  const set = (k: string, v: string | number | undefined) => {
    if (v !== undefined && v !== "") q.set(k, String(v));
  };
  set("from_ms", f.fromMs);
  set("to_ms", f.toMs);
  set("actor_kind", f.actorKind);
  set("actor", f.actor?.trim());
  set("role", f.role);
  set("action", f.action?.trim());
  set("outcome", f.outcome);
  set("ip", f.ip?.trim());
  set("target", f.target?.trim());
  for (const [k, v] of Object.entries(extra)) set(k, v);
  const s = q.toString();
  return s === "" ? "" : `?${s}`;
}

// ---------- client ----------

export interface AdminApi {
  listUsers(signal?: AbortSignal): Promise<User[]>;
  createUser(req: {
    username: string;
    role: Role;
    password?: string;
  }): Promise<{ user: User; password: string | null }>;
  /** `email: ""` removes the address. */
  updateUser(id: number, patch: { role?: Role; disabled?: boolean; email?: string }): Promise<User>;
  deleteUser(id: number): Promise<void>;
  /** Without `password` the server generates one and returns it once. */
  /** `disconnectSso` also removes the account's single sign-on identities. */
  resetPassword(id: number, password?: string, disconnectSso?: boolean): Promise<string | null>;
  listInvites(signal?: AbortSignal): Promise<Invite[]>;
  createInvite(req: { role: Role; expiresInHours?: number; note?: string }): Promise<CreatedInvite>;
  revokeInvite(id: number): Promise<void>;
  listSessions(signal?: AbortSignal): Promise<LiveSession[]>;
  kickSession(sid: string): Promise<void>;
  listBans(all?: boolean, signal?: AbortSignal): Promise<Ban[]>;
  /** Resolves with the new ban and the number of sessions that were ended. */
  createBan(req: BanRequest): Promise<{ ban: Ban; kicked: number }>;
  liftBan(id: number): Promise<void>;
  audit(
    filter: AuditFilter,
    page: { limit?: number; beforeId?: number },
    signal?: AbortSignal,
  ): Promise<AuditPage>;
  /** URL of the export download (the browser handles the attachment). */
  exportUrl(filter: AuditFilter, format: ExportFormat): string;
  getGuestPolicy(signal?: AbortSignal): Promise<GuestPolicy>;
  putGuestPolicy(p: GuestPolicy): Promise<GuestPolicy>;
  getAuditSettings(
    signal?: AbortSignal,
  ): Promise<{ settings: AuditSettings; stats: AuditStats | null }>;
  putAuditSettings(s: AuditSettings): Promise<AuditSettings>;
  getLimits(signal?: AbortSignal): Promise<Limits>;
  putLimits(l: Limits): Promise<Limits>;
  /** The stored per-device policies; devices without an entry are open. */
  getDevicePolicies(signal?: AbortSignal): Promise<DevicePolicy[]>;
  /** Resolves with the saved policy and how many sessions lost the device and were ended. */
  putDevicePolicy(p: DevicePolicy): Promise<{ policy: DevicePolicy; endedSessions: number }>;
  /** Back to the open default. */
  resetDevicePolicy(device: string): Promise<DevicePolicy>;
  getShareLinks(signal?: AbortSignal): Promise<ShareLink[]>;
  /** Resolves with the new link and its token, which is never shown again. */
  createShareLink(input: ShareLinkInput): Promise<{ link: ShareLink; token: string }>;
  updateShareLink(id: number, input: ShareLinkInput): Promise<ShareLink>;
  revokeShareLink(id: number): Promise<ShareLink>;
  /** A new token; the old one stops working at once. */
  rotateShareLink(id: number): Promise<{ link: ShareLink; token: string }>;
  deleteShareLink(id: number): Promise<void>;
  getClientReportPolicy(signal?: AbortSignal): Promise<ClientReportPolicy>;
  putClientReportPolicy(p: ClientReportPolicy): Promise<ClientReportPolicy>;
  getOidc(signal?: AbortSignal): Promise<OidcView>;
  /** Give the identity of the refused sign-in `refusalId` to an account. */
  linkRefusal(refusalId: string, userId: number): Promise<void>;
  unlinkIdentity(userId: number, identityId: number): Promise<void>;
  /** `keepIssuer`: save an issuer that looks like an endpoint URL as entered. */
  putOidc(s: OidcSettings, opts?: { force?: boolean }): Promise<OidcView>;
  /** Run discovery against the given draft (not saved), or the saved settings without one. */
  testOidc(draft?: OidcSettings): Promise<OidcTestResult>;
}

export interface SelfApi {
  list(signal?: AbortSignal): Promise<MySession[]>;
  revoke(sid: string): Promise<void>;
}

const ADMIN = "/api/v1/admin";

export function createAdminApi(fetchImpl?: FetchLike): AdminApi {
  const call = (method: string, url: string, body?: unknown, signal?: AbortSignal) =>
    request(method, url, { body, signal, fetchImpl });
  const id = encodeURIComponent;

  return {
    async listUsers(signal) {
      const r = await call("GET", `${ADMIN}/users`, undefined, signal);
      return isJson(r.body) ? list(r.body.users).map(parseUser) : bad("users");
    },
    async createUser({ username, role, password }) {
      const r = await call("POST", `${ADMIN}/users`, {
        username,
        role,
        ...(password ? { password } : {}),
      });
      if (!isJson(r.body)) return bad("create user");
      return { user: parseUser(r.body.user), password: strOrNull(r.body.password) };
    },
    async updateUser(userId, patch) {
      const r = await call("PATCH", `${ADMIN}/users/${userId}`, patch);
      return isJson(r.body) ? parseUser(r.body.user) : bad("user");
    },
    async deleteUser(userId) {
      await call("DELETE", `${ADMIN}/users/${userId}`);
    },
    async resetPassword(userId, password, disconnectSso) {
      const r = await call("POST", `${ADMIN}/users/${userId}/password`, {
        ...(password ? { password } : {}),
        ...(disconnectSso ? { disconnect_sso: true } : {}),
      });
      return isJson(r.body) ? strOrNull(r.body.password) : null;
    },
    async listInvites(signal) {
      const r = await call("GET", `${ADMIN}/invites`, undefined, signal);
      return isJson(r.body) ? list(r.body.invites).map(parseInvite) : bad("invites");
    },
    async createInvite({ role, expiresInHours, note }) {
      const r = await call("POST", `${ADMIN}/invites`, {
        role,
        ...(expiresInHours !== undefined ? { expires_in_hours: expiresInHours } : {}),
        ...(note ? { note } : {}),
      });
      if (!isJson(r.body) || typeof r.body.token !== "string") return bad("create invite");
      return {
        invite: parseInvite(r.body.invite),
        token: r.body.token,
        path: str(r.body.path, `/invite/${r.body.token}`),
      };
    },
    async revokeInvite(inviteId) {
      await call("DELETE", `${ADMIN}/invites/${inviteId}`);
    },
    async listSessions(signal) {
      const r = await call("GET", `${ADMIN}/sessions`, undefined, signal);
      return isJson(r.body) ? list(r.body.sessions).map(parseLiveSession) : bad("sessions");
    },
    async kickSession(sid) {
      await call("DELETE", `${ADMIN}/sessions/${id(sid)}`);
    },
    async listBans(all, signal) {
      const r = await call("GET", `${ADMIN}/bans${all ? "?state=all" : ""}`, undefined, signal);
      return isJson(r.body) ? list(r.body.bans).map(parseBan) : bad("bans");
    },
    async createBan({ target, reason, expiresInMinutes, kick }) {
      const r = await call("POST", `${ADMIN}/bans`, {
        ...target,
        ...(reason ? { reason } : {}),
        ...(expiresInMinutes !== undefined ? { expires_in_minutes: expiresInMinutes } : {}),
        ...(kick !== undefined ? { kick } : {}),
      });
      if (!isJson(r.body)) return bad("create ban");
      return { ban: parseBan(r.body.ban), kicked: num(r.body.kicked) };
    },
    async liftBan(banId) {
      await call("DELETE", `${ADMIN}/bans/${banId}`);
    },
    async audit(filter, page, signal) {
      const r = await call(
        "GET",
        `${ADMIN}/audit${auditQuery(filter, { limit: page.limit, before_id: page.beforeId })}`,
        undefined,
        signal,
      );
      return parseAuditPage(r.body);
    },
    exportUrl(filter, format) {
      return `${ADMIN}/audit/export${auditQuery(filter, { format })}`;
    },
    async getGuestPolicy(signal) {
      return parseGuestPolicy((await call("GET", `${ADMIN}/guest-policy`, undefined, signal)).body);
    },
    async putGuestPolicy(p) {
      return parseGuestPolicy(
        (await call("PUT", `${ADMIN}/guest-policy`, guestPolicyBody(p))).body,
      );
    },
    async getAuditSettings(signal) {
      return parseAuditSettings(
        (await call("GET", `${ADMIN}/audit-settings`, undefined, signal)).body,
      );
    },
    async putAuditSettings(s) {
      return parseAuditSettings(
        (await call("PUT", `${ADMIN}/audit-settings`, auditSettingsBody(s))).body,
      ).settings;
    },
    async getClientReportPolicy(signal) {
      return parseClientReportPolicy(
        (await call("GET", `${ADMIN}/client-report-policy`, undefined, signal)).body,
      );
    },
    async putClientReportPolicy(p) {
      return parseClientReportPolicy(
        (await call("PUT", `${ADMIN}/client-report-policy`, clientReportPolicyBody(p))).body,
      );
    },
    async linkRefusal(refusalId, userId) {
      await call("POST", `${ADMIN}/oidc/link`, { refusal_id: refusalId, user_id: userId });
    },
    async unlinkIdentity(userId, identityId) {
      await call("DELETE", `${ADMIN}/users/${userId}/identities/${identityId}`);
    },
    async getOidc(signal) {
      return parseOidcView((await call("GET", `${ADMIN}/oidc`, undefined, signal)).body);
    },
    async putOidc(s, opts) {
      const query = opts?.force ? "?force=true" : "";
      return parseOidcView((await call("PUT", `${ADMIN}/oidc${query}`, oidcSettingsBody(s))).body);
    },
    async testOidc(draft) {
      const body = draft ? oidcSettingsBody(draft) : undefined;
      return parseOidcTest((await call("POST", `${ADMIN}/oidc/test`, body)).body);
    },
    async getLimits(signal) {
      return parseLimits((await call("GET", `${ADMIN}/limits`, undefined, signal)).body);
    },
    async getDevicePolicies(signal) {
      const r = await call("GET", `${ADMIN}/device-policies`, undefined, signal);
      return isJson(r.body) ? list(r.body.policies).map(parseDevicePolicy) : bad("device policies");
    },
    async putDevicePolicy(p) {
      const r = await call("PUT", `${ADMIN}/device-policies/${id(p.device)}`, devicePolicyBody(p));
      if (!isJson(r.body)) return bad("device policy");
      return {
        policy: parseDevicePolicy(r.body.policy),
        endedSessions: num(r.body.ended_sessions),
      };
    },
    async resetDevicePolicy(device) {
      const r = await call("DELETE", `${ADMIN}/device-policies/${id(device)}`);
      return isJson(r.body) ? parseDevicePolicy(r.body.policy) : bad("device policy");
    },
    async getShareLinks(signal) {
      const r = await call("GET", `${ADMIN}/share-links`, undefined, signal);
      return isJson(r.body) ? list(r.body.links).map(parseShareLink) : bad("share links");
    },
    async createShareLink(input) {
      const r = await call("POST", `${ADMIN}/share-links`, shareLinkBody(input));
      if (!isJson(r.body) || typeof r.body.token !== "string") return bad("create share link");
      return { link: parseShareLink(r.body.link), token: r.body.token };
    },
    async updateShareLink(linkId, input) {
      const r = await call("PUT", `${ADMIN}/share-links/${linkId}`, shareLinkBody(input));
      return isJson(r.body) ? parseShareLink(r.body.link) : bad("share link");
    },
    async revokeShareLink(linkId) {
      const r = await call("POST", `${ADMIN}/share-links/${linkId}/revoke`);
      return isJson(r.body) ? parseShareLink(r.body.link) : bad("share link");
    },
    async rotateShareLink(linkId) {
      const r = await call("POST", `${ADMIN}/share-links/${linkId}/rotate`);
      if (!isJson(r.body) || typeof r.body.token !== "string") return bad("rotate share link");
      return { link: parseShareLink(r.body.link), token: r.body.token };
    },
    async deleteShareLink(linkId) {
      await call("DELETE", `${ADMIN}/share-links/${linkId}`);
    },
    async putLimits(l) {
      return parseLimits(
        (
          await call("PUT", `${ADMIN}/limits`, {
            listener_max_vfos: l.listenerMaxVfos,
            operator_max_vfos: l.operatorMaxVfos,
          })
        ).body,
      );
    },
  };
}

export function createSelfApi(fetchImpl?: FetchLike): SelfApi {
  return {
    async list(signal) {
      const r = await request("GET", "/api/v1/me/sessions", { signal, fetchImpl });
      return isJson(r.body) ? list(r.body.sessions).map(parseMySession) : bad("sessions");
    },
    async revoke(sid) {
      await request("DELETE", `/api/v1/me/sessions/${encodeURIComponent(sid)}`, { fetchImpl });
    },
  };
}
