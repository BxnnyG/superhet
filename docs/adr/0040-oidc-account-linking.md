# ADR-0040: Linking and unlinking single sign-on identities in the app

**Status:** accepted (2026-12-23)

## Context

ADR-0019 links an identity to an account only during a sign-in, through a verified email address. A provider that sends no address leaves the person with `no_account` and nothing to do about it: in a real case only a manual `INSERT` into `superhet.oidc_identities` helped. Identities also could not be seen or removed in the app.

## Decision

1. **Connect by yourself.** A signed-in account with a password calls `POST /api/v1/auth/oidc/link` with that password (session, `Origin` required, sign-in rate limiter) and gets the provider URL. The attempt is a normal pending attempt (state, nonce, PKCE, browser binding cookie) that also remembers the user and the session. The callback accepts it only for the same user in the same session, then stores the link. It signs nobody in, creates no account and changes no role or session. The sign-in path never links through this.
2. **The session cookie stays `SameSite=Strict`.** A browser therefore omits it when a provider on another site sends it back. For a connect attempt without a session cookie the callback answers, once and without using anything up, a page of its own origin that requests the callback again; that navigation carries the cookie. Relaxing the cookie, or finishing through a second request of the web UI, were rejected: the first weakens every route, the second moves the session check away from the place where the token is verified.
3. **Disconnect by yourself** (`DELETE` on the same path, with the password). Refused for accounts without a password and while password sign-in is off. Sessions that came from the removed identity end, except the one asking.
4. **Admins see and unlink** identities in the user list (`DELETE /api/v1/admin/users/{id}/identities/{identity}`). Unlinking ends the sessions that came from the identity and is refused if no enabled admin could sign in afterwards, checked in one transaction under the same lock as the other last-admin checks.
5. **Admins link from a refusal.** The note about a `no_account` refusal keeps issuer, subject, name and address of the verified token, in memory, under a random id. `POST /api/v1/admin/oidc/link` names that id and an account; issuer and subject are never taken from a request, so only an identity the provider really asserted can be linked. A replaced, expired or already used id is refused.
6. **`Origin` is mandatory** on the four new state-changing routes. Elsewhere a request without it is treated as a non-browser client; these routes exist for the web UI only.
7. **Audit.** `auth.oidc_link` with `by` = `self`, `admin` or `email`; `auth.oidc_unlink` with `by` = `self` or `admin`.

## Consequences

- No migration: the `superhet.oidc_identities` table of ADR-0019 is enough.
- With `link_by_email` on, an unlinked identity is linked again at its next sign-in if the verified address still matches. To keep somebody out, disable the account or change its address.
- With `sync_roles`, a connected account takes the provider's role at its next sign-in through the provider, not at the moment of connecting.
- The admin decides who a refused identity belongs to from what the provider sent. The confirmation shows name, address, subject and time; anybody with an account at the provider can produce such a refusal, so the admin has to know that it was the right person.
- Accounts created by single sign-on have no password and cannot disconnect; an admin can set one first.
