//! Connecting and disconnecting one's own single sign-on identity
//! (docs/adr/0040-oidc-account-linking.md).
//!
//! `GET/POST/DELETE /api/v1/auth/oidc/link`: a signed-in account reads its identities, starts an
//! attempt to connect one (confirmed with the password) or removes them. The attempt comes back
//! through the ordinary callback, which hands it to [`finish_link`]. Nothing here signs anybody
//! in, creates an account or changes a role.

use std::time::Instant;

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use superhet_bus::audit::Outcome;
use superhet_db::oidc as db;

use super::config::{Identity, OidcSettings};
use super::flow::{self, LinkTarget};
use super::refusal;
use super::routes::{failure_code, verify};
use crate::auth::routes::{
    account_who, check_rate, invalid_credentials, parse_json, record_failure,
};
use crate::auth::{
    AuthState, ClientInfo, Reply, Session, db_failed, error, flatten, json_reply, password,
    require_origin, token, unauthenticated,
};

const LINK_PATH: &str = "/api/v1/auth/oidc/link";

pub(super) fn router() -> Router<AuthState> {
    Router::new().route(LINK_PATH, get(show).post(start).delete(disconnect))
}

fn refuse(code: &str, message: &str) -> Response {
    error(StatusCode::CONFLICT, code, Some(message))
}

/// The signed-in account. A pending forced password change blocks everything, as elsewhere.
async fn session_of(auth: &AuthState, headers: &HeaderMap) -> Result<Session, Response> {
    let session = auth
        .authenticate(headers)
        .await
        .map_err(db_failed)?
        .ok_or_else(unauthenticated)?;
    if session.must_change_password {
        return Err(error(
            StatusCode::FORBIDDEN,
            "password_change_required",
            None,
        ));
    }
    Ok(session)
}

/// Whether the account has a local password at all.
async fn password_hash_of(auth: &AuthState, user_id: i64) -> Result<Option<String>, Response> {
    Ok(superhet_db::auth::find_user_by_id(auth.db()?, user_id)
        .await
        .map_err(db_failed)?
        .map(|u| u.password_hash)
        .filter(|hash| hash != db::LOCKED_PASSWORD_HASH))
}

async fn show(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    flatten(show_inner(&auth, &headers).await)
}

async fn show_inner(auth: &AuthState, headers: &HeaderMap) -> Reply {
    let session = session_of(auth, headers).await?;
    let identities = db::list_identities(auth.db()?, Some(session.user_id))
        .await
        .map_err(db_failed)?;
    let rows: Vec<Value> = identities
        .iter()
        .map(|i| {
            json!({
                "issuer": i.issuer,
                "subject": i.subject,
                "email": i.email,
                "linked_at_ms": i.linked_at_ms,
                "last_login_ms": i.last_login_ms,
            })
        })
        .collect();
    let active = auth.oidc_active().await;
    Ok(json_reply(
        StatusCode::OK,
        &json!({
            "enabled": active.is_some(),
            "name": active.map(|s| s.name),
            "has_password": password_hash_of(auth, session.user_id).await?.is_some(),
            "local_login": auth.local_login_allowed().await,
            "identities": rows,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmBody {
    current_password: String,
}

/// Check the current password, rate limited like a sign-in. `action` names the audit event.
async fn confirm_password(
    auth: &AuthState,
    client: &ClientInfo,
    session: &Session,
    plain: String,
    hash: String,
    action: &str,
) -> Result<(), Response> {
    check_rate(auth, client)?;
    let ok = plain.chars().count() <= password::PASSWORD_MAX
        && auth.verify_password(plain, Some(hash)).await;
    if !ok {
        record_failure(auth, client);
        tracing::warn!(ip = ?client.ip, "single sign-on link: wrong current password");
        auth.audit()
            .log(
                &who(client, session),
                action,
                Some(&session.username),
                Outcome::Denied,
                json!({"by": "self", "reason": "bad_credentials"}),
            )
            .await;
        return Err(invalid_credentials());
    }
    auth.0.limiter.record_success(client.ip);
    Ok(())
}

fn who(client: &ClientInfo, session: &Session) -> crate::audit::Who {
    account_who(
        client,
        Some(session.user_id),
        &session.username,
        Some(session.role),
    )
}

async fn start(
    State(auth): State<AuthState>,
    client: ClientInfo,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(start_inner(&auth, &client, &headers, &body).await)
}

/// Start an attempt to connect an identity: answers the provider URL the browser has to open.
async fn start_inner(
    auth: &AuthState,
    client: &ClientInfo,
    headers: &HeaderMap,
    body: &Bytes,
) -> Reply {
    require_origin(auth, headers)?;
    let pool = auth.db()?;
    let session = session_of(auth, headers).await?;
    let req: ConfirmBody = parse_json(headers, body)?;
    let Some(settings) = auth.oidc_active().await else {
        return Err(refuse("not_enabled", "Single sign-on is not enabled."));
    };
    let Some(hash) = password_hash_of(auth, session.user_id).await? else {
        return Err(refuse(
            "no_password",
            "This account has no password to confirm the change with.",
        ));
    };
    confirm_password(
        auth,
        client,
        &session,
        req.current_password,
        hash,
        "auth.oidc_link",
    )
    .await?;
    let identities = db::list_identities(pool, Some(session.user_id))
        .await
        .map_err(db_failed)?;
    let issuer = settings.issuer.trim_end_matches('/');
    if identities
        .iter()
        .any(|i| i.issuer.trim_end_matches('/') == issuer)
    {
        return Err(refuse(
            "already_linked",
            "This account is connected already. Disconnect it first.",
        ));
    }
    let unavailable = || {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            Some("Single sign-on is not available right now."),
        )
    };
    let oidc = auth.oidc();
    let provider = oidc
        .providers
        .get(
            &settings,
            oidc.env.client_secret.as_ref(),
            oidc.env.allow_http,
            false,
        )
        .await
        .map_err(|err| {
            tracing::warn!(%err, "OIDC linking could not start");
            unavailable()
        })?;
    let request = provider.authorize(&settings.request_scopes());
    let binding = token::generate_token().map_err(|_| unavailable())?;
    let target = LinkTarget {
        user_id: session.user_id,
        session: session.token_hash,
    };
    oidc.pending
        .insert_as(
            Some(target),
            &request.state,
            &binding,
            request.nonce,
            request.verifier,
            Instant::now(),
        )
        .map_err(|_| unavailable())?;
    let mut response = json_reply(StatusCode::OK, &json!({"url": request.url}));
    let cookie = HeaderValue::try_from(flow::binding_cookie(&binding, client.secure))
        .map_err(|_| unavailable())?;
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

/// The callback of a connect attempt, after state and browser binding were checked. `Err` is the
/// `oidc_error` code.
pub(super) async fn finish_link(
    auth: &AuthState,
    client: &ClientInfo,
    headers: &HeaderMap,
    settings: &OidcSettings,
    code: &str,
    pending: &flow::Pending,
    target: LinkTarget,
) -> Result<(), &'static str> {
    let pool = auth.db().map_err(|_| "unavailable")?;
    // The same account in the same session as at the start, checked before the code is spent.
    let session = auth
        .authenticate(headers)
        .await
        .map_err(|_| "unavailable")?
        .filter(|s| {
            s.user_id == target.user_id && s.token_hash == target.session && !s.must_change_password
        });
    let Some(session) = session else {
        record_failure(auth, client);
        auth.audit()
            .log(
                &account_who(client, None, "oidc", None),
                "auth.oidc_link",
                None,
                Outcome::Denied,
                json!({"by": "self", "reason": "session_changed", "user_id": target.user_id}),
            )
            .await;
        return Err("session_changed");
    };
    let denied = async |reason: &str, extra: Value| {
        let mut details = json!({"by": "self", "reason": reason});
        if let (Some(d), Some(e)) = (details.as_object_mut(), extra.as_object()) {
            d.extend(e.clone());
        }
        auth.audit()
            .log(
                &who(client, &session),
                "auth.oidc_link",
                Some(&session.username),
                Outcome::Denied,
                details,
            )
            .await;
    };
    let (provider, mut verified) = match verify(auth, settings, code, pending).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(%err, "OIDC linking failed");
            let code = failure_code(&err);
            denied("provider_failed", json!({"stage": code})).await;
            return Err(code);
        }
    };
    // Only for the address shown next to the link, so a failure changes nothing.
    if !(verified.payload.get("email").is_some()
        && verified.payload.get("email_verified").is_some())
    {
        verified.userinfo = provider
            .userinfo(auth.oidc().providers.http(), &verified)
            .await
            .unwrap_or_default();
    }
    let identity = Identity::from_claims(
        &verified.issuer,
        &verified.subject,
        &verified.payload,
        verified.userinfo.as_ref(),
        settings,
    );
    let email = identity
        .email
        .as_deref()
        .filter(|_| identity.email_verified)
        .map(refusal::text);
    let details = json!({
        "issuer": refusal::text(&identity.issuer),
        "subject": refusal::text(&identity.subject),
    });
    // The exchange and UserInfo took a while: the session and the account must still be there.
    let linked = db::link_from_session(
        pool,
        session.user_id,
        &session.token_hash,
        &identity.issuer,
        &identity.subject,
        email.as_deref(),
    )
    .await
    .map_err(|err| {
        tracing::warn!(%err, "could not store the OIDC link");
        "unavailable"
    })?;
    let Some(linked) = linked else {
        denied("session_changed", details).await;
        return Err("session_changed");
    };
    if linked == db::Linked::Conflict {
        let owner = db::find_by_identity(pool, &identity.issuer, &identity.subject)
            .await
            .map_err(|_| "unavailable")?;
        match owner {
            // Already what was asked for.
            Some(owner) if owner.id == session.user_id => return Ok(()),
            Some(_) => {
                denied("identity_in_use", details).await;
                return Err("identity_in_use");
            }
            None => {
                denied("already_linked", details).await;
                return Err("account_has_identity");
            }
        }
    }
    auth.audit()
        .log(
            &who(client, &session),
            "auth.oidc_link",
            Some(&session.username),
            Outcome::Ok,
            json!({"issuer": identity.issuer, "subject": identity.subject, "by": "self"}),
        )
        .await;
    Ok(())
}

async fn disconnect(
    State(auth): State<AuthState>,
    client: ClientInfo,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(disconnect_inner(&auth, &client, &headers, &body).await)
}

async fn disconnect_inner(
    auth: &AuthState,
    client: &ClientInfo,
    headers: &HeaderMap,
    body: &Bytes,
) -> Reply {
    require_origin(auth, headers)?;
    let pool = auth.db()?;
    let session = session_of(auth, headers).await?;
    let req: ConfirmBody = parse_json(headers, body)?;
    let Some(hash) = password_hash_of(auth, session.user_id).await? else {
        return Err(refuse(
            "no_password",
            "This account has no password, so disconnecting would lock you out. Ask an \
             administrator to set one first.",
        ));
    };
    if !auth.local_login_allowed().await {
        return Err(refuse(
            "local_login_disabled",
            "Password sign-in is switched off, so disconnecting would lock you out.",
        ));
    }
    confirm_password(
        auth,
        client,
        &session,
        req.current_password,
        hash,
        "auth.oidc_unlink",
    )
    .await?;
    let (removed, ended) = db::unlink_own(pool, session.user_id)
        .await
        .map_err(db_failed)?;
    for id in &ended {
        auth.registry().kick(&token::hex(id));
    }
    for (issuer, subject) in removed {
        auth.audit()
            .log(
                &who(client, &session),
                "auth.oidc_unlink",
                Some(&session.username),
                Outcome::Ok,
                json!({"issuer": issuer, "subject": subject, "by": "self", "ended_sessions": ended.len()}),
            )
            .await;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
    )
        .into_response())
}
