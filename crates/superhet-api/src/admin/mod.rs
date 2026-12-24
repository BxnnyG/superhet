//! Administration API under `/api/v1/admin` (role `admin`) plus the self-service session list
//! under `/api/v1/me/sessions`. Contract: `docs/api-users.md`, `docs/api-audit.md`. Role checks
//! happen in the access middleware (`access::RULES`); the handlers only deal with the request.

// Handlers use `Result<_, Response>` so `?` short-circuits straight into the HTTP answer.
#![allow(clippy::result_large_err)]

mod audit_routes;
mod backup;
mod bans;
mod decoder_history;
mod device_policies;
mod identities;
mod notifications;
mod oidc_routes;
mod report;
mod sessions;
mod settings_routes;
mod share_links;
pub(crate) mod survey;
mod updates;
mod users;

use std::sync::Arc;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    response::Response,
    routing::{delete, get, post, put},
};

use tokio::sync::Semaphore;

use crate::auth::{AuthState, error};
use crate::devices::DevicesState;

/// Request bodies are small JSON documents.
const MAX_BODY_BYTES: usize = 16 * 1024;
/// Decoder history exports at once.
const MAX_EXPORTS: usize = 2;

/// Shared state of the admin routes.
#[derive(Clone)]
pub struct AdminState {
    pub(crate) auth: AuthState,
    pub(crate) devices: DevicesState,
    pub(crate) updates: crate::updates::Updates,
    /// Decoder history exports running at once are capped (each holds a database connection
    /// between pages and a client's attention for minutes).
    pub(crate) exports: Arc<Semaphore>,
}

impl AdminState {
    /// Create the state from the auth layer and the device routes' state (for VFO lookups).
    #[must_use]
    pub fn new(auth: AuthState, devices: DevicesState, updates: crate::updates::Updates) -> Self {
        Self {
            auth,
            devices,
            updates,
            exports: Arc::new(Semaphore::new(MAX_EXPORTS)),
        }
    }
}

/// Routes of the admin API, behind the access middleware.
pub fn router(state: AdminState) -> Router {
    let limit = DefaultBodyLimit::max(MAX_BODY_BYTES);
    Router::new()
        .route(
            "/api/v1/admin/users",
            get(users::list).post(users::create).layer(limit),
        )
        .route(
            "/api/v1/admin/users/{id}",
            get(users::get)
                .patch(users::update)
                .delete(users::remove)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/users/{id}/password",
            post(users::reset_password).layer(limit),
        )
        .route(
            "/api/v1/admin/invites",
            get(users::list_invites)
                .post(users::create_invite)
                .layer(limit),
        )
        .route("/api/v1/admin/invites/{id}", delete(users::revoke_invite))
        .route("/api/v1/admin/sessions", get(sessions::list))
        .route("/api/v1/admin/sessions/{sid}", delete(sessions::kick))
        .route(
            "/api/v1/admin/bans",
            get(bans::list).post(bans::create).layer(limit),
        )
        .route("/api/v1/admin/bans/{id}", delete(bans::lift))
        .route(
            "/api/v1/auth/client-report",
            post(report::submit).layer(DefaultBodyLimit::max(
                crate::clientinfo::report::MAX_BODY_BYTES,
            )),
        )
        .route(
            "/api/v1/admin/client-report-policy",
            get(settings_routes::get_client_report_policy)
                .put(settings_routes::put_client_report_policy)
                .layer(limit),
        )
        .route("/api/v1/me/sessions", get(sessions::mine))
        .route("/api/v1/me/sessions/{sid}", delete(sessions::revoke_mine))
        .route("/api/v1/admin/backup", get(backup::overview))
        .route(
            "/api/v1/admin/backup/export",
            post(backup::export).layer(limit),
        )
        // The archive upload is streamed to disk under its own cap (SUPERHET_BACKUP_MAX_UPLOAD_MB).
        .route(
            "/api/v1/admin/backup/import",
            post(backup::import).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/v1/admin/decoder-history", get(decoder_history::list))
        .route(
            "/api/v1/admin/decoder-history/overview",
            get(decoder_history::overview),
        )
        .route(
            "/api/v1/admin/decoder-history/stats",
            get(decoder_history::stats),
        )
        .route(
            "/api/v1/admin/decoder-history/export.csv",
            get(decoder_history::export_csv),
        )
        .route(
            "/api/v1/admin/decoder-history/export.jsonl",
            get(decoder_history::export_jsonl),
        )
        .route(
            "/api/v1/admin/decoder-history/{id}",
            get(decoder_history::detail),
        )
        .route("/api/v1/admin/updates", get(updates::get))
        .route(
            "/api/v1/admin/updates/settings",
            axum::routing::put(updates::put_settings).layer(limit),
        )
        .route("/api/v1/admin/updates/check", post(updates::check))
        .route(
            "/api/v1/admin/updates/apply",
            post(updates::apply).layer(limit),
        )
        .route("/api/v1/admin/updates/job", get(updates::job))
        .route("/api/v1/admin/audit", get(audit_routes::query))
        .route("/api/v1/admin/audit/export", get(audit_routes::export))
        .route(
            "/api/v1/admin/guest-policy",
            get(settings_routes::get_guest_policy)
                .put(settings_routes::put_guest_policy)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/audit-settings",
            get(settings_routes::get_audit_settings)
                .put(settings_routes::put_audit_settings)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/oidc",
            get(oidc_routes::get).put(oidc_routes::put).layer(limit),
        )
        .route("/api/v1/admin/oidc/test", post(oidc_routes::test))
        .route(
            "/api/v1/admin/oidc/link",
            post(identities::link).layer(limit),
        )
        .route(
            "/api/v1/admin/users/{id}/identities/{identity}",
            delete(identities::unlink),
        )
        .route("/api/v1/admin/device-policies", get(device_policies::list))
        .route(
            "/api/v1/admin/device-policies/{device}",
            axum::routing::put(device_policies::put)
                .delete(device_policies::reset)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/limits",
            get(settings_routes::get_limits)
                .put(settings_routes::put_limits)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/notification-targets",
            get(notifications::list_targets)
                .post(notifications::create_target)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/notification-targets/{id}",
            axum::routing::put(notifications::update_target)
                .delete(notifications::delete_target)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/notification-targets/{id}/test",
            post(notifications::test_target),
        )
        .route(
            "/api/v1/admin/notification-rules",
            get(notifications::list_rules)
                .post(notifications::create_rule)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/notification-rules/{id}",
            axum::routing::put(notifications::update_rule)
                .delete(notifications::delete_rule)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/notification-rules/{id}/test",
            post(notifications::test_rule),
        )
        .route(
            "/api/v1/admin/notification-deliveries",
            get(notifications::list_deliveries),
        )
        .route(
            "/api/v1/admin/share-links",
            get(share_links::list)
                .post(share_links::create)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/share-links/{id}",
            axum::routing::put(share_links::update)
                .delete(share_links::remove)
                .layer(limit),
        )
        .route(
            "/api/v1/admin/share-links/{id}/revoke",
            post(share_links::revoke),
        )
        .route(
            "/api/v1/admin/share-links/{id}/rotate",
            post(share_links::rotate),
        )
        .route("/api/v1/me/push", get(notifications::my_push))
        .route(
            "/api/v1/me/push/subscriptions",
            post(notifications::subscribe).layer(limit),
        )
        .route(
            "/api/v1/me/push/subscriptions/{id}",
            delete(notifications::unsubscribe),
        )
        .route("/api/v1/admin/survey/{device}", get(survey::overview))
        .route(
            "/api/v1/admin/survey/{device}/settings",
            put(survey::put_settings).layer(limit),
        )
        .route("/api/v1/admin/survey/{device}/start", post(survey::start))
        .route("/api/v1/admin/survey/{device}/stop", post(survey::stop))
        .route(
            "/api/v1/admin/survey/{device}/channels",
            get(survey::channels),
        )
        .route(
            "/api/v1/admin/survey/{device}/channels/{id}",
            get(survey::channel).delete(survey::delete_channel),
        )
        .route("/api/v1/admin/survey/{device}/hops", get(survey::hops))
        .route(
            "/api/v1/admin/survey/{device}/heatmap",
            get(survey::heatmap),
        )
        .route("/api/v1/admin/survey/{device}/export", get(survey::export))
        .route(
            "/api/v1/admin/survey/{device}/changes",
            get(survey::changes),
        )
        .route("/api/v1/admin/survey/{device}/data", delete(survey::clear))
        .with_state(state)
}

pub(crate) fn bad(message: &str) -> Response {
    error(StatusCode::BAD_REQUEST, "invalid", Some(message))
}

pub(crate) fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "not_found", None)
}

pub(crate) fn conflict(code: &str, message: &str) -> Response {
    error(StatusCode::CONFLICT, code, Some(message))
}
