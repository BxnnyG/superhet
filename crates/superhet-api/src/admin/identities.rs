//! Linking and unlinking single sign-on identities for other people
//! (docs/adr/0040-oidc-account-linking.md).

use axum::{
    Extension,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use superhet_bus::audit::Outcome;
use superhet_db::oidc as db;

use super::{AdminState, bad, conflict, not_found};
use crate::access::Principal;
use crate::auth::{Reply, db_failed, flatten, parse_json, require_origin, token};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LinkBody {
    /// The refusal shown on the page. Issuer and subject are never taken from the request.
    refusal_id: String,
    user_id: i64,
}

/// `POST /api/v1/admin/oidc/link`: give the identity of the last `no_account` refusal to an
/// account.
pub(super) async fn link(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(link_inner(&state, &me, &headers, &body).await)
}

async fn link_inner(
    state: &AdminState,
    me: &Principal,
    headers: &HeaderMap,
    body: &Bytes,
) -> Reply {
    require_origin(&state.auth, headers)?;
    let pool = state.auth.db()?;
    let req: LinkBody = parse_json(headers, body)?;
    let refusal = &state.auth.oidc().refusal;
    let Some(identity) = refusal.identity_of(&req.refusal_id) else {
        return Err(conflict(
            "refusal_gone",
            "That sign-in attempt is not the last refused one any more. Reload the page.",
        ));
    };
    let user = superhet_db::users::get(pool, req.user_id)
        .await
        .map_err(db_failed)?
        .ok_or_else(not_found)?;
    if user.disabled {
        return Err(conflict("disabled", "That account is disabled."));
    }
    let email = identity
        .email
        .as_deref()
        .filter(|_| identity.email_verified);
    match db::link(pool, user.id, &identity.issuer, &identity.subject, email)
        .await
        .map_err(db_failed)?
    {
        db::Linked::Done => {}
        db::Linked::Conflict => {
            return Err(conflict(
                "already_linked",
                "That account or that identity is linked already.",
            ));
        }
    }
    refusal.clear_id(&req.refusal_id);
    state
        .auth
        .audit()
        .log(
            &me.who(),
            "auth.oidc_link",
            Some(&user.username),
            Outcome::Ok,
            json!({"issuer": identity.issuer, "subject": identity.subject, "by": "admin"}),
        )
        .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn parse_id(raw: &str) -> Result<i64, Response> {
    raw.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| bad("invalid id"))
}

/// `DELETE /api/v1/admin/users/{id}/identities/{identity}`.
pub(super) async fn unlink(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Path((id, identity)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    flatten(unlink_inner(&state, &me, &id, &identity, &headers).await)
}

async fn unlink_inner(
    state: &AdminState,
    me: &Principal,
    id: &str,
    identity: &str,
    headers: &HeaderMap,
) -> Reply {
    require_origin(&state.auth, headers)?;
    let pool = state.auth.db()?;
    let (id, identity) = (parse_id(id)?, parse_id(identity)?);
    let user = superhet_db::users::get(pool, id)
        .await
        .map_err(db_failed)?
        .ok_or_else(not_found)?;
    let sso = state.auth.oidc_active().await;
    let sso_issuer = sso.as_ref().map(|s| s.issuer.as_str());
    match db::unlink(pool, id, identity, sso_issuer)
        .await
        .map_err(db_failed)?
    {
        db::Unlinked::Done {
            issuer,
            subject,
            ended,
        } => {
            for session in &ended {
                state.auth.registry().kick(&token::hex(session));
            }
            state
                .auth
                .audit()
                .log(
                    &me.who(),
                    "auth.oidc_unlink",
                    Some(&user.username),
                    Outcome::Ok,
                    json!({"issuer": issuer, "subject": subject, "by": "admin", "ended_sessions": ended.len()}),
                )
                .await;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        db::Unlinked::LastAdmin => {
            state
                .auth
                .audit()
                .log(
                    &me.who(),
                    "auth.oidc_unlink",
                    Some(&user.username),
                    Outcome::Denied,
                    json!({"by": "admin", "reason": "last_admin"}),
                )
                .await;
            Err(conflict(
                "last_admin",
                "No enabled admin could sign in any more. Set a password for an admin or link \
                 another one first.",
            ))
        }
        db::Unlinked::NotFound => Err(not_found()),
    }
}
