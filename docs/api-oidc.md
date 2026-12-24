# OIDC login (superhet-api)

Optional single sign-on next to the local accounts; design in ADR-0019. Off by default.

## Setup

1. Register a client at the provider: type web application, grant `authorization_code`, redirect URI `<public URL>/api/v1/auth/oidc/callback` (shown on the admin page once the public URL is set). For logout also register the post-logout redirect URI `<public URL>/` and, for back-channel logout, the URL `<public URL>/api/v1/auth/oidc/backchannel-logout` (both shown on the admin page; see "Logout"). Hand-run recipes for Authentik and Keycloak: `docs/oidc-providers.md`.
2. Configure either in the admin console (Settings, "Single sign-on") or through the environment. The client secret is environment-only.
3. Use "Test connection" (`POST /api/v1/admin/oidc/test`) to run discovery, then enable.

## What is the issuer

The issuer is the base address under which the provider publishes its discovery document: Superhet requests `<issuer>/.well-known/openid-configuration` and the document's own `issuer` field must equal what you entered, character for character (so a trailing slash matters). It is **not** the authorization, token or discovery URL. Nothing is guessed at login time; a wrong issuer only fails there. Written from the providers' documentation, not verified against live installations (see `docs/oidc-providers.md`).

- **ZITADEL**: the domain of the instance, `https://auth.example` (no path). `https://auth.example/oauth/v2/authorize` is the authorization endpoint and is *not* the issuer. Its ID tokens name the project and every application in it as audiences, not only Superhet, so switch on **Accept other audiences when the token was issued to this client** (`accept_audiences_with_azp`, env `SUPERHET_OIDC_ACCEPT_AUDIENCES_WITH_AZP`): further audiences are then accepted only if the token's `azp` is the client id. Without it a login fails with "is not a trusted audience", which names only the first unknown one; listing them all under **Extra trusted audiences** (`trusted_audiences`, env `SUPERHET_OIDC_TRUSTED_AUDIENCES`, comma separated) works too, until the project gets another application. Email and roles: recipe in `docs/oidc-providers.md`.
- **Authentik**: per application, `https://authentik.example/application/o/<slug>/` with the trailing slash, shown as "OpenID Configuration Issuer" on the provider page. `.../application/o/authorize/` is shared by all applications and is not an issuer.
- **Keycloak**: per realm, `https://keycloak.example/realms/<realm>` (older versions `/auth/realms/<realm>`). `.../protocol/openid-connect/auth` is an endpoint of that realm.
- **Pocket ID**: the address of the instance, `https://id.example` (no path).

Callback URL to register at the provider (shown, with a copy button, on the admin page): `<public URL>/api/v1/auth/oidc/callback`. The admin page warns when the public URL is not the address the page is open at, because the provider sends the browser back to the public URL.

### When the issuer is wrong

- If the issuer ends in a known endpoint path (`/authorize`, `/token`, `/oauth/v2/authorize`, `/protocol/openid-connect/auth`, `/.well-known/openid-configuration`, ...) the admin form says so and offers the likely issuer behind a "Use this issuer" button.
- `PUT /api/v1/admin/oidc` checks the issuer before it stores anything. It runs when the configuration is enabled, or when the issuer looks like an endpoint URL. An issuer that works as entered is kept as entered. Otherwise obvious slips are corrected, but only when the provider's own document at the corrected address names exactly that address as its `issuer`: a trailing slash, a trailing `/.well-known/openid-configuration` and known endpoint paths (`/oauth/v2/authorize`, `/authorize`, `/oauth2/authorize`, `/protocol/openid-connect/auth`, `/token`, ...). The corrected issuer is saved and the answer carries `"normalized_from"` with what was entered (`null` otherwise); the admin page shows it. Wider guesses (a parent path, adding a slash) are never applied, only offered by "Test connection".
- When nothing works, an enabled configuration is **not** saved: 400 `{"error": "discovery_failed", "message", "url", "status", "suggested_issuer"?, "hint"?}` names the discovery URL that was tried, the HTTP status and the cause (a document that names another issuer says which one in the cause). A disabled configuration with an endpoint-shaped issuer is refused with 400 `{"error": "issuer_is_endpoint", "message", "suggested_issuer"}` (`suggested_issuer` is null where it cannot be told, e.g. Authentik's shared endpoints). `?force=true` (older name `keep_issuer`) saves the issuer as entered without these checks, for a real issuer that merely ends like an endpoint (a Keycloak realm called `token`) or a provider that is down for now; the admin page offers "Save as entered" and "Save anyway". After a forced save of an enabled configuration the answer carries `"discovery"` (same shape as the test result) and the page warns that sign-in will fail.
- `POST /api/v1/admin/oidc/test` runs discovery and answers `{"ok": true, "issuer", "end_session", "endpoints": {"authorization", "token", "jwks", "userinfo", "end_session"}, "audiences": [...]}` (`audiences`: the client ID plus `trusted_audiences`; a test has no ID token, so whether a real token fits shows only at sign-in) or `{"ok": false, "error", "url", "status", ...}`. Without a body it tests the settings in effect; with a body (the settings document, as in `PUT`) it tests that draft without saving it, which is what the form's "Test connection" button sends.
- When discovery fails, "Test connection" additionally asks a small fixed set of candidates on the **same origin** only: the likely issuer, the entered URL with the trailing slash toggled, and its parent paths down to the origin (at most 6). It uses the same client as every provider request (no redirects, 5 s connect and 15 s total timeout per request, https unless the issuer itself is plain http, 20 s for the whole search) and skips the search when the host is unreachable. A candidate is returned as `suggested_issuer` only if the document it serves names exactly that candidate as its `issuer`. The result is a suggestion; applying it is up to you.
- The last failed discovery during a real sign-in attempt (time, requested URL, HTTP status, cause) is kept in memory and shown to admins on the page (`last_error` in `GET /api/v1/admin/oidc`) until the next success, a settings change or a restart. The login page and `GET /api/v1/auth/status` stay generic ("Single sign-on is not available right now.").

### When a sign-in is refused

The login page only says that it did not work. Admins see the cause on the same page: the last refused sign-in is kept in memory (`last_refusal` in `GET /api/v1/admin/oidc`: `{"at", "code", "message", "claims", "id", "identity"}`) for up to 24 hours, until that person gets in, the settings change or the api restarts. What any visitor can cause without signing in at the provider (a cancelled sign-in, a made-up code) never replaces it. `message` says what was missing (no email address, an unverified one, no account with it, no groups in the configured claim and which claim looks like it, a rejected audience) and `claims` lists the names, never the values, of the claims the provider sent about the user. The audit event `auth.oidc_login_failed` carries the same text as `detail`.

For `no_account`, `identity` is who was refused: `{"issuer", "subject", "name", "email", "email_verified"}` from the verified token, completed from UserInfo (asked once more here, best effort). An admin can give it to an account with "Link to account" (`POST /api/v1/admin/oidc/link` with `{"refusal_id": id, "user_id"}`, `docs/api-users.md`); link only if you know that this attempt was that person. `identity` is `null` for every other refusal.

## Claims

Email address, user name and groups are read from the ID token. If it lacks one that this sign-in uses, Superhet asks the provider's UserInfo endpoint with the access token of the same login and fills the gap. A claim the ID token has wins. The email address and its `email_verified` always come from the same source: if the ID token has only one of the two and UserInfo has an address, both are taken from UserInfo.

- **Needed** are the groups if they decide the role (groups are assigned to roles here, and the account is new or `sync_roles` is on), and `email` with `email_verified` for a first sign-in with `link_by_email`. If they cannot be read (no answer, any HTTP status but 200, not JSON, no `sub`, not https), the sign-in is refused (`unavailable`): unknown is neither "no groups" nor "no address", so an outage takes or gives nobody a role and creates no second account.
- **Helpful** are the username claim and the email address for an account that is created. If they cannot be read, that is logged and the sign-in goes on.
- If nothing depends on UserInfo, it is not asked. Roles kept in Superhet (`sync_roles` off) make the sign-in of existing accounts independent of it.

- The answer must be about the same `sub`. Another one is never used, and refuses the sign-in (`token_invalid`) if a needed claim depends on it.
- Groups may be an array of names, one name, or an object whose keys are the names (ZITADEL roles). A key counts only if its value is `true` or an object with text in it (ZITADEL: `{"admin": {"<organisation id>": "<domain>"}}`).

## Environment

If `SUPERHET_OIDC_ISSUER` is set, the whole configuration comes from these variables and the admin page is read-only.

- `SUPERHET_OIDC_ISSUER`, `SUPERHET_OIDC_CLIENT_ID`, `SUPERHET_PUBLIC_URL`
- `SUPERHET_OIDC_CLIENT_SECRET` or `SUPERHET_OIDC_CLIENT_SECRET_FILE` (also in database mode; omit for a public client)
- `SUPERHET_OIDC_NAME` (button label, default "Single sign-on"), `SUPERHET_OIDC_SCOPES` (besides `openid`, default `email profile`, comma or space separated)
- `SUPERHET_OIDC_GROUPS_CLAIM` (default `groups`, dotted path for nested claims), `SUPERHET_OIDC_USERNAME_CLAIM` (default `preferred_username`)
- `SUPERHET_OIDC_ADMIN_GROUPS`, `..._OPERATOR_GROUPS`, `..._LISTENER_GROUPS` (comma separated), `SUPERHET_OIDC_DEFAULT_ROLE` (`listener`/`operator`/`admin`; empty = refuse users no group matches)
- `SUPERHET_OIDC_AUTO_PROVISION`, `SUPERHET_OIDC_LINK_BY_EMAIL`, `SUPERHET_OIDC_SYNC_ROLES` (default on), `SUPERHET_OIDC_LOCAL_LOGIN` (default on)
- `SUPERHET_OIDC_RP_LOGOUT`, `SUPERHET_OIDC_BACKCHANNEL_LOGOUT` (both default on; see "Logout")
- `SUPERHET_OIDC_KEEP_LOCAL_LOGIN` (recovery: password logins on whatever the settings say), `SUPERHET_OIDC_ALLOW_HTTP` (accept plain-http providers on non-loopback hosts; insecure)

## Connecting and disconnecting your own account

Account menu, "Single sign-on" (`docs/adr/0040-oidc-account-linking.md`). It needs the account's password; accounts without one (created by single sign-on) can do neither.

- `GET /api/v1/auth/oidc/link` (session): `{"enabled", "name", "has_password", "local_login", "identities": [{"issuer", "subject", "email", "linked_at_ms", "last_login_ms"}]}`.
- `POST /api/v1/auth/oidc/link` with `{"current_password"}` (session, `Origin` required, rate limited like a sign-in): `{"url"}`, to be opened in the same browser; sets the binding cookie. `401 invalid_credentials`, `409 not_enabled` / `no_password` / `already_linked`, `503 unavailable`.
- The provider sends the browser to the ordinary callback. It connects the identity only if the session is the same one as at the start, then redirects to `/?oidc_linked=1`, or to `/?oidc_error=<code>` (`session_changed`, `identity_in_use`, `account_has_identity`, or one of the sign-in codes). No session is created or changed and no role is touched. Because the session cookie is `SameSite=Strict`, the callback may first answer a small page that requests it again from this origin.
- `DELETE /api/v1/auth/oidc/link` with `{"current_password"}`: `204`; every session that came from the identity ends, also the one asking if it is one. `409 no_password` / `local_login_disabled`: it would lock you out.

## Rules

- Role: highest matching group list (admin > operator > listener), else default role, else refused. With `sync_roles` the role follows the provider at every login.
- Unknown identity: refused, unless `auto_provision` creates a passwordless account, or `link_by_email` finds exactly one local account with that address and the provider says `email_verified: true` with it. Addresses are set per user by an admin (`PATCH /api/v1/admin/users/{id}` with `email`, `""` removes).
- Password logins can be disabled (`local_login: false`) only while an enabled admin is linked to an identity at the configured issuer and OIDC is usable.

## Logout

Design in ADR-0024. Two independent switches, both default on (admin page, "Sign-out", or `SUPERHET_OIDC_RP_LOGOUT` / `SUPERHET_OIDC_BACKCHANNEL_LOGOUT` in environment mode).

- **Signing out of Superhet ends the provider session too** (`rp_logout`, OIDC RP-Initiated Logout 1.0). Only for a session that came from OIDC, and only when the provider's discovery document has an `end_session_endpoint`; otherwise logout stays local (204). `POST /api/v1/auth/logout` then answers 200 `{"end_session_url"}` and the web UI navigates there. The URL carries `id_token_hint` (the ID token of that login, kept with the session), `client_id`, `post_logout_redirect_uri` (`<public URL>/`, register it at the provider) and a random `state`. The local session is already gone when the browser leaves; the provider's answer is not needed. "Test connection" reports whether the provider advertises the endpoint.
- **The provider ends Superhet sessions** (`backchannel_logout`, OIDC Back-Channel Logout 1.0). The provider POSTs `application/x-www-form-urlencoded` `logout_token=<JWT>` to `<public URL>/api/v1/auth/oidc/backchannel-logout` when the user signs out there or an admin ends the session. The token is accepted only if its signature verifies against the provider's published keys (asymmetric algorithms only; refreshed once on an unknown key), `iss` is the provider, `aud` contains our client id, `iat` is recent (5 minutes, 1 minute skew), `exp` (if present) has not passed, `events` has the back-channel logout member, `sub` or `sid` is present, there is no `nonce`, and the `jti` was not seen before. With `sid` (the ID token's session id, stored per session at login) the sessions of that provider session end; with only `sub`, all OIDC sessions of the linked account at that issuer; with both, a session must match both. Password sessions of the same account are untouched. Answers: 200 (also when no session matched), 400 `{"error": "<reason>"}` for a refused token (`invalid_request` for a missing token or wrong content type, `not_enabled`), 429 when too many refused requests came from one address, 503 when the provider or the database is unreachable.
- A provider that does not put `sid` into the ID token can still log users out by `sub`. If it sends neither, back-channel logout cannot match anything.

## Endpoints

- `GET /api/v1/auth/oidc/login` (public): 302 to the provider; sets the binding cookie. When OIDC is off or busy it answers 302 to `/?oidc_error=not_enabled` (`rate_limited`, `unavailable`, `busy`).
- `GET /api/v1/auth/oidc/callback` (public): completes the login, sets the session cookie, 302 to `/`; on failure 302 to `/?oidc_error=<code>` (`invalid_state`, `expired`, `binding_mismatch`, `token_invalid`, `unavailable`, `no_account`, `no_role`, `disabled`, `already_linked`, `rate_limited`, ...). Never a JSON error.
- `POST /api/v1/auth/oidc/backchannel-logout` (public, called by the provider, not the browser): see "Logout".
- `GET /api/v1/auth/status` gains `"oidc": {"enabled": bool, "name": string|null, "login_url": string|null}`; the login page shows "Sign in with <name>".
- Admin (role admin, CSRF header as for other admin writes): `GET`/`PUT /api/v1/admin/oidc` return `{"oidc": {...settings...}, "source": "env"|"database", "redirect_url", "client_secret_set", "oidc_admin_exists", "local_login_active", "keep_local_login"}` (`PUT` answers 409 `managed_by_env` in env mode); `POST /api/v1/admin/oidc/test` returns `{"ok": bool, "issuer"?, "end_session"?, "error"?, "status"?, "url"?, "hint"?, "suggested_issuer"?}` (`status`/`url`: HTTP status and discovery URL of a failed request; `hint`, `suggested_issuer`: see "When the issuer is wrong"). The view also carries `last_error` (`{at, issuer, url, status, message}` or null). The view also carries `post_logout_url` and `backchannel_url` (null until the public URL is set), the settings carry `rp_logout` and `backchannel_logout`.
- Users in `docs/api-users.md` responses carry `email`, `oidc` and `identities`.

Audit actions: `auth.oidc_backchannel_logout`, `auth.logout` (`provider_logout`), `auth.oidc_login`, `auth.oidc_login_failed`, `auth.oidc_link`, `auth.oidc_unlink`, `auth.oidc_provision`, `user.role_change` (`source: oidc`), `settings.change`.
