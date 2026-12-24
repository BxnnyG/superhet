//! OIDC settings (`/api/v1/admin/oidc`, `/api/v1/admin/oidc/test`), docs/api-oidc.md.

use axum::{
    Extension,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde_json::{Value, json};
use superhet_bus::audit::Outcome;

use super::settings_routes::{changed_keys, store_failed, to_value};
use super::{AdminState, bad, conflict};
use crate::access::Principal;
use crate::auth::oidc::diagnose::{Verdict, check_issuer, diagnose};
use crate::auth::oidc::{OidcSettings, Source, hints};
use crate::auth::{Reply, db_failed, flatten, guard_origin, json_reply, parse_json};

/// The settings document with everything the admin page shows next to it.
async fn view(state: &AdminState) -> Result<Value, Response> {
    let auth = &state.auth;
    let (settings, source) = auth.oidc_settings().await;
    let env = &auth.oidc().env;
    let oidc_admin = match auth.db() {
        Ok(db) => superhet_db::oidc::has_active_oidc_admin(db, &settings.issuer)
            .await
            .map_err(db_failed)?,
        Err(_) => false,
    };
    Ok(json!({
        "oidc": to_value(&settings),
        "source": source,
        "redirect_url": settings.redirect_url().ok(),
        "post_logout_url": settings.post_logout_url().ok(),
        "backchannel_url": settings.backchannel_url().ok(),
        "client_secret_set": env.client_secret.is_some(),
        "oidc_admin_exists": oidc_admin,
        "local_login_active": auth.local_login_allowed().await,
        "keep_local_login": env.keep_local_login,
        "last_error": auth.oidc().providers.last_error(),
        "last_refusal": auth.oidc().refusal.get(),
    }))
}

pub(super) async fn get(State(state): State<AdminState>) -> Response {
    flatten(get_inner(&state).await)
}

async fn get_inner(state: &AdminState) -> Reply {
    Ok(json_reply(StatusCode::OK, &view(state).await?))
}

/// `PUT /api/v1/admin/oidc?force=true` (older name `keep_issuer`) saves the issuer as entered,
/// without the discovery check and the endpoint-URL refusal.
#[derive(serde::Deserialize, Default)]
pub(super) struct PutQuery {
    #[serde(default, alias = "keep_issuer")]
    force: bool,
}

pub(super) async fn put(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Query(query): Query<PutQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(put_inner(&state, &me, &headers, &body, query.force).await)
}

async fn put_inner(
    state: &AdminState,
    me: &Principal,
    headers: &HeaderMap,
    body: &Bytes,
    force: bool,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    let db = state.auth.db()?;
    let (old, source) = state.auth.oidc_settings().await;
    if source == Source::Env {
        return Err(conflict(
            "managed_by_env",
            "OIDC is configured through SUPERHET_OIDC_* environment variables",
        ));
    }
    let mut new: OidcSettings = parse_json(headers, body)?;
    new.validate(state.auth.oidc().env.allow_http)
        .map_err(|m| bad(&m))?;
    let mut normalized_from = None;
    // An enabled configuration must reach its provider, and an endpoint URL where the issuer
    // belongs is caught even while it is off. Obvious slips (endpoint path, trailing slash) are
    // corrected once the provider's own document confirms the corrected issuer; anything else
    // is refused with the reason, so a wrong issuer never gets saved silently.
    let entered = new.issuer.trim();
    let endpoint_like = hints::issuer_hint(entered);
    if !force && !entered.is_empty() && (new.enabled || endpoint_like.is_some()) {
        let env = &state.auth.oidc().env;
        match check_issuer(
            state.auth.oidc().providers.http(),
            &new,
            env.client_secret.as_ref(),
            env.allow_http,
        )
        .await
        {
            Verdict::Accepted(_) => {}
            Verdict::Normalised { from, issuer } => {
                new.issuer = issuer;
                new.validate(env.allow_http).map_err(|m| bad(&m))?;
                normalized_from = Some(from);
            }
            Verdict::Rejected(found) if new.enabled => {
                let mut body = found.to_json();
                body["error"] = json!("discovery_failed");
                let tried = found.url.as_deref().map_or_else(String::new, |u| {
                    let status = found
                        .status
                        .map_or_else(String::new, |s| format!(" (HTTP {s})"));
                    format!(" Tried {u}{status}.")
                });
                body["message"] = json!(format!(
                    "Nothing was saved: the provider could not be used with this issuer.{tried} {}",
                    found.error.as_deref().unwrap_or("Discovery failed.")
                ));
                return Err(json_reply(StatusCode::BAD_REQUEST, &body));
            }
            Verdict::Rejected(_) => {
                if let Some(hint) = endpoint_like {
                    return Err(json_reply(
                        StatusCode::BAD_REQUEST,
                        &json!({
                            "error": "issuer_is_endpoint",
                            "message": hint.message,
                            "suggested_issuer": hint.suggested,
                        }),
                    ));
                }
            }
        }
    }
    // Password logins may only go away while somebody can still sign in as admin through OIDC.
    let switching_off = new.enabled && !new.local_login;
    if switching_off
        && !superhet_db::oidc::has_active_oidc_admin(db, &new.issuer)
            .await
            .map_err(db_failed)?
    {
        return Err(conflict(
            "no_oidc_admin",
            "link at least one enabled admin account to an OIDC identity before switching \
             password logins off",
        ));
    }
    state
        .auth
        .settings()
        .put_oidc(&new, &me.name)
        .await
        .map_err(store_failed)?;
    state.auth.oidc().providers.clear().await;
    state.auth.oidc().refusal.clear();
    state
        .auth
        .audit()
        .log(
            &me.who(),
            "settings.change",
            Some("oidc"),
            Outcome::Ok,
            json!({"changed": changed_keys(&to_value(&old), &to_value(&new)), "enabled": new.enabled}),
        )
        .await;
    let mut body = view(state).await?;
    body["normalized_from"] = json!(normalized_from);
    // Saved either way; an enabled configuration that cannot discover its provider is reported
    // next to it so the admin sees the problem now, not when the first person fails to sign in.
    body["discovery"] = if new.enabled {
        let env = &state.auth.oidc().env;
        let found = diagnose(
            state.auth.oidc().providers.http(),
            &new,
            env.client_secret.as_ref(),
            env.allow_http,
        )
        .await;
        found.to_json()
    } else {
        Value::Null
    };
    Ok(json_reply(StatusCode::OK, &body))
}

/// Run discovery against the effective settings, enabled or not, and report what the provider
/// says. Provider problems are an answer (`ok: false`), not an error status.
pub(super) async fn test(
    State(state): State<AdminState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(test_inner(&state, &headers, &body).await)
}

async fn test_inner(state: &AdminState, headers: &HeaderMap, body: &Bytes) -> Reply {
    let auth = &state.auth;
    let env = &auth.oidc().env;
    // A body is a draft that is tested without saving it; no body tests what is in effect.
    let settings: OidcSettings = if body.is_empty() {
        auth.oidc_settings().await.0
    } else {
        guard_origin(auth, headers)?;
        parse_json(headers, body)?
    };
    settings.validate(env.allow_http).map_err(|m| bad(&m))?;
    if settings.issuer.trim().is_empty() {
        return Err(bad("issuer is not set"));
    }
    let found = diagnose(
        auth.oidc().providers.http(),
        &settings,
        env.client_secret.as_ref(),
        env.allow_http,
    )
    .await;
    Ok(json_reply(StatusCode::OK, &found.to_json()))
}
