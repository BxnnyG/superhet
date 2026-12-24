import { useCallback, useState, type SyntheticEvent } from "react";
import { ROLE_LABEL } from "../auth/permissions";
import { HttpError, describeHttpError } from "../http";
import { Alert, Badge, Button, Dialog, Select, TextField, Toggle, toasts } from "../ui";
import {
  type AdminApi,
  type OidcLastRefusal,
  type OidcSettings,
  type OidcTestResult,
  type RefusedIdentity,
} from "./api";
import { Card, LoadState, SaveBar, SectionHeader, copyText } from "./common";
import { issuerHint, publicUrlMismatch } from "./oidcHints";
import { useDraft } from "./useDraft";
import { useLoad } from "./useLoad";

const DEFAULT_ROLE_OPTIONS = [
  { value: "", label: "Refuse sign-in" },
  { value: "listener", label: ROLE_LABEL.listener },
  { value: "operator", label: ROLE_LABEL.operator },
  { value: "admin", label: ROLE_LABEL.admin },
];

/** `a, b ,c` to `["a", "b", "c"]`. */
export function parseList(text: string): string[] {
  return text
    .split(",")
    .map((s) => s.trim())
    .filter((s) => s !== "");
}

const isLoopback = (host: string): boolean =>
  host === "localhost" || host === "[::1]" || /^127(\.\d{1,3}){3}$/.test(host);

function urlProblem(label: string, raw: string): string | null {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    return `${label} is not a valid URL.`;
  }
  if (url.protocol !== "https:" && !(url.protocol === "http:" && isLoopback(url.hostname))) {
    return `${label} must be an https:// URL (plain http only for localhost).`;
  }
  if (url.username || url.password) return `${label} must not contain credentials.`;
  return null;
}

/** What is wrong with the settings before they are sent (the server validates again). */
export function oidcProblem(s: OidcSettings): string | null {
  if (s.name.trim() === "" || s.name.trim().length > 40)
    return "The button label needs 1-40 characters.";
  if (!s.enabled) return null;
  const issuer = urlProblem("The issuer", s.issuer);
  if (issuer) return issuer;
  if (s.clientId.trim() === "") return "Enter the client ID registered at the provider.";
  const pub = urlProblem("The public URL", s.publicUrl);
  if (pub) return pub;
  if (
    s.defaultRole === "" &&
    s.adminGroups.length + s.operatorGroups.length + s.listenerGroups.length === 0
  ) {
    return "Map at least one group to a role or choose a default role, otherwise nobody can sign in.";
  }
  return null;
}

/** A URL derived from the public URL, to register at the provider, with a copy button. */
function UrlLine({
  label,
  url,
  copyLabel,
}: {
  label: string;
  url: string | null;
  copyLabel: string;
}) {
  return (
    <div className="flex flex-col gap-1">
      <span className="text-xs font-medium text-fg-muted">{label}</span>
      <div className="flex items-center gap-2">
        <code className="min-w-0 flex-1 truncate rounded-md bg-surface-2 px-3 py-2 text-xs">
          {url ?? "Set the public URL first."}
        </code>
        {url && (
          <Button
            size="sm"
            onClick={() => void copyText(url, copyLabel)}
            aria-label={`Copy the ${copyLabel.toLowerCase()}`}
          >
            Copy
          </Button>
        )}
      </div>
    </div>
  );
}

/** "This is probably what you meant" with a button that puts it into the form (not saved). */
function IssuerSuggestion({
  message,
  suggested,
  onUse,
}: {
  message: string;
  suggested: string | null;
  onUse: (issuer: string) => void;
}) {
  return (
    <Alert tone="warn">
      <p>{message}</p>
      {suggested && (
        <p className="mt-2 flex flex-wrap items-center gap-2">
          <code className="rounded bg-surface-2 px-2 py-1 text-xs text-fg">{suggested}</code>
          <Button size="sm" onClick={() => onUse(suggested)}>
            Use this issuer
          </Button>
        </p>
      )}
    </Alert>
  );
}

/** Which discovery request failed and how, for the admin who has to find out why. */
function describeFailure(f: {
  url: string | null;
  status: number | null;
  message: string | null;
}): string {
  const parts = [];
  if (f.status !== null) parts.push(`HTTP ${f.status}`);
  if (f.url) parts.push(f.url);
  return `${parts.join(" from ")}${parts.length ? ": " : ""}${f.message ?? "unknown error"}`;
}

function ListField({
  label,
  value,
  onChange,
  hint,
}: {
  label: string;
  value: string[];
  onChange: (v: string[]) => void;
  hint?: string;
}) {
  const [text, setText] = useState(value.join(", "));
  const parsed = parseList(text);
  // An outside change (Discard, reload) wins over what is typed.
  if (parsed.length !== value.length || parsed.some((v, i) => v !== value[i])) {
    setText(value.join(", "));
  }
  return (
    <TextField
      label={label}
      hint={hint}
      spellCheck={false}
      value={text}
      onChange={(e) => {
        setText(e.target.value);
        onChange(parseList(e.target.value));
      }}
    />
  );
}

/** Who was refused, with the button that gives their identity to an account. */
function RefusedPerson({
  api,
  refusal,
  identity,
  onLinked,
}: {
  api: AdminApi;
  refusal: OidcLastRefusal;
  identity: RefusedIdentity;
  onLinked: () => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="mt-2 flex flex-col items-start gap-2">
      <RefusedDetails identity={identity} at={refusal.at} />
      <Button size="sm" onClick={() => setOpen(true)}>
        Link to account
      </Button>
      {open && (
        <LinkDialog
          api={api}
          refusal={refusal}
          identity={identity}
          onClose={() => setOpen(false)}
          onLinked={() => {
            setOpen(false);
            onLinked();
          }}
        />
      )}
    </div>
  );
}

function RefusedDetails({ identity, at }: { identity: RefusedIdentity; at: number }) {
  return (
    <dl className="grid w-full grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 text-xs">
      <dt>Name (as sent by the provider)</dt>
      <dd className="break-all">{identity.name ?? "not sent"}</dd>
      <dt>Email (as sent by the provider)</dt>
      <dd className="break-all">
        {identity.email ?? "not sent"}
        {identity.email && !identity.emailVerified ? " (not verified)" : ""}
      </dd>
      <dt>Subject</dt>
      <dd className="break-all font-mono">{identity.subject}</dd>
      <dt>Time</dt>
      <dd>{new Date(at * 1000).toLocaleString()}</dd>
    </dl>
  );
}

function LinkDialog({
  api,
  refusal,
  identity,
  onClose,
  onLinked,
}: {
  api: AdminApi;
  refusal: OidcLastRefusal;
  identity: RefusedIdentity;
  onClose: () => void;
  onLinked: () => void;
}) {
  const load = useCallback((s: AbortSignal) => api.listUsers(s), [api]);
  const users = useLoad(load);
  const [userId, setUserId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const issuer = identity.issuer.replace(/\/+$/, "");
  const eligible = (users.data ?? []).filter(
    (u) => !u.disabled && !u.identities.some((i) => i.issuer.replace(/\/+$/, "") === issuer),
  );
  const chosen = eligible.find((u) => String(u.id) === userId);

  const submit = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (busy || !chosen) return;
    setBusy(true);
    setError(null);
    try {
      await api.linkRefusal(refusal.id, chosen.id);
      toasts.push({ tone: "success", title: `Identity linked to ${chosen.username}` });
      onLinked();
    } catch (err) {
      setError(describeHttpError(err));
      setBusy(false);
    }
  };

  return (
    <Dialog title="Link to account" onClose={onClose}>
      <form onSubmit={submit} className="flex flex-col gap-4">
        {error && <Alert>{error}</Alert>}
        <RefusedDetails identity={identity} at={refusal.at} />
        <Alert tone="warn">
          Link only if you know that this sign-in was the person the account belongs to. They will
          be able to sign in as that account, with its role.
        </Alert>
        <LoadState loading={users.loading} error={users.error} onRetry={users.reload} />
        {users.data && (
          <Select
            label="Account"
            value={userId}
            onChange={setUserId}
            options={[
              { value: "", label: "Choose an account" },
              ...eligible.map((u) => ({
                value: String(u.id),
                label: `${u.username} (${ROLE_LABEL[u.role]})`,
              })),
            ]}
          />
        )}
        <div className="flex justify-end gap-2">
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={busy || !chosen}>
            {chosen ? `Link to ${chosen.username}` : "Link"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function OidcSection({ api }: { api: AdminApi }) {
  const load = useCallback((s: AbortSignal) => api.getOidc(s), [api]);
  const loaded = useLoad(load);
  const [saved, setSaved] = useState<typeof loaded.data>(null);
  const view = saved ?? loaded.data;
  const draft = useDraft(view?.settings ?? null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [test, setTest] = useState<OidcTestResult | null>(null);
  const [testing, setTesting] = useState(false);
  /** The server refused the issuer (endpoint-shaped, or discovery failed); saving anyway needs a second click. */
  const [refusal, setRefusal] = useState<"endpoint" | "discovery" | null>(null);
  /** The issuer as entered, when the server corrected it on save. */
  const [normalizedFrom, setNormalizedFrom] = useState<string | null>(null);
  /** Discovery result of the last save of an enabled configuration. */
  const [afterSave, setAfterSave] = useState<OidcTestResult | null>(null);
  const s = draft.value;
  const readOnly = view?.source === "env";
  const problem = s ? oidcProblem(s) : null;
  const endpointHint = s ? issuerHint(s.issuer) : null;
  const originMismatch = s ? publicUrlMismatch(s.publicUrl, window.location.origin) : null;

  const update = (patch: Partial<OidcSettings>) => {
    if (s) {
      draft.set({ ...s, ...patch });
      setTest(null);
      setAfterSave(null);
      setRefusal(null);
      setNormalizedFrom(null);
      setError(null);
    }
  };

  const save = async (force = false) => {
    if (!s || problem) return;
    setBusy(true);
    setError(null);
    setRefusal(null);
    setNormalizedFrom(null);
    try {
      const view = await api.putOidc(s, { force });
      setSaved(view);
      setAfterSave(view.discovery);
      setNormalizedFrom(view.normalizedFrom);
      toasts.push({ tone: "success", title: "Single sign-on settings saved" });
    } catch (e) {
      setError(describeHttpError(e));
      setRefusal(
        e instanceof HttpError && e.code === "issuer_is_endpoint"
          ? "endpoint"
          : e instanceof HttpError && e.code === "discovery_failed"
            ? "discovery"
            : null,
      );
    } finally {
      setBusy(false);
    }
  };

  const runTest = async () => {
    setTesting(true);
    setTest(null);
    try {
      setTest(await api.testOidc(s ?? undefined));
    } catch (e) {
      setTest({
        ok: false,
        issuer: null,
        error: describeHttpError(e),
        endSession: false,
        status: null,
        url: null,
        hint: null,
        suggestedIssuer: null,
        endpoints: null,
        audiences: [],
      });
    } finally {
      setTesting(false);
    }
  };

  return (
    <div>
      <SectionHeader
        title="Single sign-on"
        description="Let people sign in with an OpenID Connect provider such as Authentik, Keycloak, Pocket ID or Google, next to local accounts."
      />
      <LoadState loading={loaded.loading} error={loaded.error} onRetry={loaded.reload} />
      {s && view && (
        <div className="flex flex-col gap-6">
          {readOnly && (
            <Alert tone="info">
              This configuration comes from the SUPERHET_OIDC_* environment variables and cannot be
              changed here. Remove SUPERHET_OIDC_ISSUER to manage it on this page.
            </Alert>
          )}
          <fieldset
            disabled={readOnly || busy}
            className="m-0 flex min-w-0 flex-col gap-6 border-0 p-0"
          >
            <Card title="Provider">
              <div className="flex flex-col gap-4 p-4">
                <Toggle
                  label="Offer single sign-on on the login page"
                  checked={s.enabled}
                  onChange={(enabled) => update({ enabled })}
                />
                <div className="grid gap-4 sm:grid-cols-2">
                  <TextField
                    label="Button label"
                    hint="Shown as “Sign in with …”."
                    maxLength={40}
                    value={s.name}
                    onChange={(e) => update({ name: e.target.value })}
                  />
                  <TextField
                    label="Client ID"
                    spellCheck={false}
                    value={s.clientId}
                    onChange={(e) => update({ clientId: e.target.value })}
                  />
                </div>
                <TextField
                  label="Issuer URL"
                  placeholder="https://auth.example.org/application/o/superhet/"
                  hint="The provider's discovery document is read from <issuer>/.well-known/openid-configuration."
                  spellCheck={false}
                  value={s.issuer}
                  onChange={(e) => update({ issuer: e.target.value })}
                />
                {endpointHint && (
                  <IssuerSuggestion
                    message={endpointHint.message}
                    suggested={endpointHint.suggested}
                    onUse={(issuer) => update({ issuer })}
                  />
                )}
                <ListField
                  label="Extra trusted audiences"
                  hint="Only when the provider lists more than the client ID in the token audience and does not name the client in azp."
                  value={s.trustedAudiences}
                  onChange={(trustedAudiences) => update({ trustedAudiences })}
                />
                <Toggle
                  label="Accept other audiences when the token was issued to this client (azp)"
                  checked={s.acceptAudiencesWithAzp}
                  onChange={(acceptAudiencesWithAzp) => update({ acceptAudiencesWithAzp })}
                />
                <p className="-mt-2 text-xs text-fg-subtle">
                  For ZITADEL: it lists the project and every application in it as audiences. Tokens
                  with extra audiences are then accepted only if their azp claim is this client ID.
                </p>
                <TextField
                  label="Public URL of this instance"
                  placeholder="https://sdr.example.org"
                  hint="Where users reach Superhet in their browser; the redirect URI is derived from it."
                  spellCheck={false}
                  value={s.publicUrl}
                  onChange={(e) => update({ publicUrl: e.target.value })}
                />
                {originMismatch && <Alert tone="warn">{originMismatch}</Alert>}
                <UrlLine
                  label="Callback URL (redirect URI) to register at the provider"
                  url={view.redirectUrl}
                  copyLabel="Callback URL"
                />
                <p className="text-xs text-fg-subtle">
                  Client secret:{" "}
                  {view.clientSecretSet ? (
                    <Badge tone="success">set</Badge>
                  ) : (
                    <Badge tone="neutral">not set</Badge>
                  )}{" "}
                  The secret is never stored in the database or shown here. Provide it to the api
                  service as SUPERHET_OIDC_CLIENT_SECRET (or SUPERHET_OIDC_CLIENT_SECRET_FILE).
                  Providers that offer a public client with PKCE do not need one.
                </p>
              </div>
            </Card>

            <Card
              title="Roles"
              description="Groups are read from the ID token, or from the provider's UserInfo endpoint if they are missing there. A user gets the highest role any of their groups grants."
            >
              <div className="flex flex-col gap-4 p-4">
                <div className="grid gap-4 sm:grid-cols-2">
                  <TextField
                    label="Groups claim"
                    hint="Dotted for nested claims, e.g. realm_access.roles. ZITADEL project roles: urn:zitadel:iam:org:project:roles."
                    spellCheck={false}
                    value={s.groupsClaim}
                    onChange={(e) => update({ groupsClaim: e.target.value })}
                  />
                  <ListField
                    label="Scopes"
                    hint="Besides openid. Add groups if your provider needs it."
                    value={s.scopes}
                    onChange={(scopes) => update({ scopes })}
                  />
                </div>
                <ListField
                  label="Admin groups"
                  hint="Comma separated."
                  value={s.adminGroups}
                  onChange={(adminGroups) => update({ adminGroups })}
                />
                <ListField
                  label="Operator groups"
                  value={s.operatorGroups}
                  onChange={(operatorGroups) => update({ operatorGroups })}
                />
                <ListField
                  label="Listener groups"
                  value={s.listenerGroups}
                  onChange={(listenerGroups) => update({ listenerGroups })}
                />
                <Select
                  label="Role for everybody else"
                  value={s.defaultRole}
                  onChange={(v) => update({ defaultRole: v as OidcSettings["defaultRole"] })}
                  options={DEFAULT_ROLE_OPTIONS}
                />
              </div>
            </Card>

            <Card title="Accounts">
              <div className="flex flex-col gap-4 p-4">
                <Toggle
                  label="Create an account on first sign-in"
                  checked={s.autoProvision}
                  onChange={(autoProvision) => update({ autoProvision })}
                />
                <p className="-mt-2 text-xs text-fg-subtle">
                  Off: only people who already have an account (or are linked below) can sign in.
                </p>
                <Toggle
                  label="Link to an existing account by verified email address"
                  checked={s.linkByEmail}
                  onChange={(linkByEmail) => update({ linkByEmail })}
                />
                <p className="-mt-2 text-xs text-fg-subtle">
                  The first sign-in is linked to the local account with the same email address, but
                  only if the provider marks the address as verified. Set addresses on the Users
                  page. Only enable this if you trust the provider to verify addresses.
                </p>
                <Toggle
                  label="Roles follow the provider's groups at every sign-in"
                  checked={s.syncRoles}
                  onChange={(syncRoles) => update({ syncRoles })}
                />
                <p className="-mt-2 text-xs text-fg-subtle">
                  Off: the role is set when the account is created and changed only here. The last
                  active admin is never demoted.
                </p>
                <TextField
                  label="Username claim"
                  hint="Proposed login name for new accounts."
                  spellCheck={false}
                  value={s.usernameClaim}
                  onChange={(e) => update({ usernameClaim: e.target.value })}
                />
              </div>
            </Card>

            <Card title="Sign-out">
              <div className="flex flex-col gap-3 p-4">
                <Toggle
                  label="Signing out of Superhet also ends the provider session"
                  checked={s.rpLogout}
                  onChange={(rpLogout) => update({ rpLogout })}
                />
                <p className="-mt-2 text-xs text-fg-subtle">
                  Only for sessions that came from single sign-on, and only if the provider
                  advertises an end session endpoint. Register the post-logout redirect URI below at
                  the provider.
                </p>
                <UrlLine
                  label="Post-logout redirect URI to register at the provider"
                  url={view.postLogoutUrl}
                  copyLabel="Post-logout redirect URI"
                />
                <Toggle
                  label="Accept back-channel logout from the provider"
                  checked={s.backchannelLogout}
                  onChange={(backchannelLogout) => update({ backchannelLogout })}
                />
                <p className="-mt-2 text-xs text-fg-subtle">
                  When the user signs out at the provider (or an admin ends their session there),
                  the matching Superhet sessions end too. Register the URL below as the client's
                  back-channel logout URL; the provider must be able to reach it.
                </p>
                <UrlLine
                  label="Back-channel logout URL to register at the provider"
                  url={view.backchannelUrl}
                  copyLabel="Back-channel logout URL"
                />
              </div>
            </Card>

            <Card title="Password sign-in">
              <div className="flex flex-col gap-3 p-4">
                <Toggle
                  label="Allow signing in with a password"
                  checked={s.localLogin}
                  disabled={s.localLogin && !view.oidcAdminExists}
                  onChange={(localLogin) => update({ localLogin })}
                />
                <p className="text-xs text-fg-subtle">
                  {view.oidcAdminExists
                    ? "At least one enabled admin can sign in through single sign-on, so password sign-in may be switched off. If no such admin remains, the password form comes back on its own."
                    : "Password sign-in can be switched off only after an admin account has signed in through single sign-on (or was linked to it)."}
                  {view.keepLocalLogin &&
                    " SUPERHET_OIDC_KEEP_LOCAL_LOGIN is set: password sign-in stays available."}
                </p>
              </div>
            </Card>
          </fieldset>

          {view.lastError && (
            <Alert tone="warn">
              <p className="font-medium">
                The last sign-in attempt could not reach the provider (
                {new Date(view.lastError.at * 1000).toLocaleString()}).
              </p>
              <p className="mt-1">{describeFailure(view.lastError)}</p>
              <p className="mt-1 text-xs">
                People only see “Single sign-on is not available right now.” This note is kept until
                the next successful attempt or a change of these settings.
              </p>
            </Alert>
          )}
          {view.lastRefusal && (
            <Alert tone="warn">
              <p className="font-medium">
                The last sign-in through the provider was refused (
                {new Date(view.lastRefusal.at * 1000).toLocaleString()}).
              </p>
              <p className="mt-1">{view.lastRefusal.message}</p>
              {view.lastRefusal.claims.length > 0 && (
                <p className="mt-1 break-words text-xs">
                  The provider sent these claims: {view.lastRefusal.claims.join(", ")}.
                </p>
              )}
              {view.lastRefusal.identity && (
                <RefusedPerson
                  api={api}
                  refusal={view.lastRefusal}
                  identity={view.lastRefusal.identity}
                  onLinked={() => {
                    setSaved(null);
                    loaded.reload();
                  }}
                />
              )}
              <p className="mt-1 text-xs">
                The login page only shows a general message. This note is kept until the next
                successful sign-in or a change of these settings.
              </p>
            </Alert>
          )}
          {afterSave && !afterSave.ok && (
            <Alert tone="warn">
              <p className="font-medium">
                Saved, but the provider could not be used. Signing in with single sign-on will fail
                until this is fixed.
              </p>
              <p className="mt-1">{describeFailure({ ...afterSave, message: afterSave.error })}</p>
            </Alert>
          )}
          {normalizedFrom && (
            <Alert tone="info">
              The issuer was corrected from {normalizedFrom} to {view.settings.issuer}. The provider
              confirmed the corrected address.
            </Alert>
          )}
          {refusal && (
            <Alert tone="warn">
              <p>
                {refusal === "endpoint"
                  ? "The issuer was not saved because it looks like an endpoint URL. If it really is the issuer of your provider, save it as entered."
                  : "The settings were not saved because the provider cannot be used with this issuer (see the message below). If the provider is only temporarily down, save anyway."}
              </p>
              <p className="mt-2">
                <Button size="sm" onClick={() => void save(true)} disabled={busy}>
                  {refusal === "endpoint" ? "Save as entered" : "Save anyway"}
                </Button>
              </p>
            </Alert>
          )}
          {problem && <Alert tone="warn">{problem}</Alert>}
          {(test?.suggestedIssuer || (afterSave && !afterSave.ok && afterSave.suggestedIssuer)) && (
            <IssuerSuggestion
              message="The provider publishes its discovery document under a different issuer on the same host."
              suggested={test?.suggestedIssuer ?? afterSave?.suggestedIssuer ?? null}
              onUse={(issuer) => update({ issuer })}
            />
          )}
          {test && (
            <Alert tone={test.ok ? "info" : "danger"}>
              {test.ok
                ? `The provider answered. Issuer: ${test.issuer ?? ""}. ${test.endSession ? "It supports ending its session on sign-out." : "It does not advertise an end session endpoint, so signing out here leaves the provider session alone."}`
                : `The provider could not be used: ${describeFailure({ ...test, message: test.error })}`}
              {test.ok && test.endpoints && (
                <dl className="mt-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs">
                  <dt>Authorization</dt>
                  <dd className="break-all font-mono">{test.endpoints.authorization}</dd>
                  <dt>Token</dt>
                  <dd className="break-all font-mono">
                    {test.endpoints.token ?? "not advertised"}
                  </dd>
                  <dt>Keys</dt>
                  <dd className="break-all font-mono">{test.endpoints.jwks}</dd>
                  <dt>UserInfo</dt>
                  <dd className="break-all font-mono">
                    {test.endpoints.userinfo ?? "not advertised"}
                  </dd>
                  <dt>End session</dt>
                  <dd className="break-all font-mono">
                    {test.endpoints.endSession ?? "not advertised"}
                  </dd>
                </dl>
              )}
              {test.ok && test.audiences.length > 0 && (
                <p className="mt-2 text-xs">
                  ID tokens are accepted with the audiences {test.audiences.join(", ")}. A test has
                  no token to check, so a mismatch only shows at sign-in; if it says “not a trusted
                  audience”, accept audiences by azp (ZITADEL) or add the extra one under trusted
                  audiences.
                </p>
              )}
            </Alert>
          )}
          <Card className="sticky bottom-4 z-10 shadow-pop">
            <div className="flex flex-col">
              <div className="flex items-center gap-2 border-b border-border px-4 py-3">
                <Button onClick={() => void runTest()} disabled={testing || s.issuer.trim() === ""}>
                  {testing ? "Testing…" : "Test connection"}
                </Button>
                <span className="text-xs text-fg-subtle">
                  {draft.dirty ? "Tests the settings above, saved or not." : ""}
                </span>
              </div>
              {!readOnly && (
                <SaveBar
                  dirty={draft.dirty}
                  busy={busy}
                  error={error}
                  onSave={() => void save()}
                  onDiscard={() => {
                    draft.discard();
                    setError(null);
                  }}
                />
              )}
            </div>
          </Card>
        </div>
      )}
    </div>
  );
}
