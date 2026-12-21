//! Version, update check and update hand-over (`/api/v1/admin/updates`, ADR-0037,
//! `docs/updates.md`). Admin only; the mutating calls need an allowed `Origin` like every other
//! admin endpoint and are written to the audit log.
//!
//! The api never touches Docker itself. An update is handed to the optional `superhet-updater`
//! service (a separate container with the Docker socket) after a logical backup has been written.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    Extension,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use superhet_backup::schedule::{self, RunOptions};
use superhet_bus::audit::Outcome;

use super::{AdminState, bad, conflict};
use crate::access::Principal;
use crate::auth::{Reply, db_failed, error, flatten, guard_origin, json_reply, parse_json};
use crate::updates::{Channel, Config};

/// `GET /api/v1/admin/updates`: build, check status, newer releases and the updater.
pub(super) async fn get(State(state): State<AdminState>) -> Response {
    flatten(get_inner(&state).await)
}

async fn get_inner(state: &AdminState) -> Reply {
    let mut doc = state.updates.describe().await.map_err(db_failed)?;
    let updater = if state.updates.updater_configured() {
        match state.updates.updater_status().await {
            Ok(status) => json!({"configured": true, "reachable": true, "status": status}),
            Err(reason) => json!({"configured": true, "reachable": false, "error": reason}),
        }
    } else {
        json!({"configured": false, "reachable": false})
    };
    if let Some(map) = doc.as_object_mut() {
        map.insert("updater".into(), updater);
    }
    Ok(json_reply(StatusCode::OK, &doc))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsBody {
    enabled: Option<bool>,
    channel: Option<String>,
}

/// `PUT /api/v1/admin/updates/settings` `{"enabled":bool,"channel":"auto"|"stable"|"prerelease"}`
pub(super) async fn put_settings(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(put_settings_inner(&state, &me, &headers, &body).await)
}

async fn put_settings_inner(
    state: &AdminState,
    me: &Principal,
    headers: &HeaderMap,
    body: &Bytes,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    let req: SettingsBody = parse_json(headers, body)?;
    let updates = &state.updates;
    if req.enabled.is_some() && updates.lock().is_some() {
        return Err(conflict(
            "locked",
            "SUPERHET_UPDATE_CHECK fixes the update check; remove it to use the switch",
        ));
    }
    let mut config = updates.config().await.map_err(db_failed)?;
    if let Some(enabled) = req.enabled {
        config.enabled = Some(enabled);
    }
    if let Some(channel) = req.channel {
        let parsed = Channel::parse(&channel)
            .ok_or_else(|| bad("channel must be auto, stable or prerelease"))?;
        config.channel = parsed.name().to_owned();
    }
    updates
        .put_config(&Config { ..config.clone() }, &me.name)
        .await
        .map_err(db_failed)?;
    state
        .auth
        .audit()
        .log(
            &me.who(),
            "system.update_settings",
            None,
            Outcome::Ok,
            json!({"enabled": updates.enabled(&config), "channel": config.channel}),
        )
        .await;
    get_inner(state).await
}

/// `POST /api/v1/admin/updates/check`: ask the release server now (throttled).
pub(super) async fn check(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    headers: HeaderMap,
) -> Response {
    flatten(check_inner(&state, &me, &headers).await)
}

async fn check_inner(state: &AdminState, me: &Principal, headers: &HeaderMap) -> Reply {
    guard_origin(&state.auth, headers)?;
    let config = state.updates.config().await.map_err(db_failed)?;
    if !state.updates.enabled(&config) {
        return Err(conflict("disabled", "the update check is switched off"));
    }
    let outcome = state.updates.check_manual().await;
    if let Err(message) = &outcome {
        state
            .auth
            .audit()
            .log(
                &me.who(),
                "system.update_check",
                None,
                Outcome::Error,
                json!({"error": message}),
            )
            .await;
        // The failure is part of the state document; the card shows it.
    }
    get_inner(state).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyBody {
    version: String,
    /// Update although the backup before it failed (or was not wanted).
    #[serde(default)]
    skip_backup: bool,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Write a logical backup next to the scheduled ones; returns the file name.
async fn backup(state: &AdminState) -> Result<String, String> {
    let pool = state.updates.pool().ok_or("no database")?;
    let conf = state.updates.backup_conf();
    let options = RunOptions {
        dir: conf.dir.clone(),
        // Pre-update archives are rare and small; never rotate away the scheduled ones.
        keep: usize::MAX,
        passphrase: conf.passphrase.clone(),
        include_credentials: conf.credentials && conf.passphrase.is_some(),
        include_history: false,
    };
    schedule::run_once(pool, now_secs(), &options)
        .await
        .map(|stored| stored.name)
        .map_err(|e| e.to_string())
}

/// `POST /api/v1/admin/updates/apply` `{"version":"0.1.0-alpha.5","skip_backup":false}`
pub(super) async fn apply(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(apply_inner(&state, &me, &headers, &body).await)
}

async fn apply_inner(
    state: &AdminState,
    me: &Principal,
    headers: &HeaderMap,
    body: &Bytes,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    let req: ApplyBody = parse_json(headers, body)?;
    let updates = &state.updates;
    let _gate = updates
        .apply_gate()
        .ok_or_else(|| conflict("busy", "an update is already being started"))?;
    // Only what the check offers: the UI cannot be used to install arbitrary tags.
    let offered = updates.offered().await.map_err(db_failed)?;
    let Some(release) = offered.filter(|r| r.version == req.version) else {
        return Err(conflict(
            "not_offered",
            "that version is not the newer release of the update channel; check again",
        ));
    };
    let unavailable = |reason: &str| {
        conflict(
            "updater_unavailable",
            &format!("{reason}; use the manual commands instead"),
        )
    };
    if !updates.updater_configured() {
        return Err(unavailable("the updater service is not set up"));
    }
    let who = me.who();
    let status = match updates.updater_status().await {
        Ok(status) => status,
        Err(reason) => {
            state
                .auth
                .audit()
                .log(
                    &who,
                    "system.update_start",
                    Some(&release.version),
                    Outcome::Error,
                    json!({"stage": "updater", "error": reason, "to": release.version}),
                )
                .await;
            return Err(unavailable(&reason));
        }
    };
    if status.pointer("/job/state").and_then(Value::as_str) == Some("running") {
        return Err(conflict("busy", "an update is already running"));
    }
    let backup_name = if req.skip_backup {
        None
    } else {
        match backup(state).await {
            Ok(name) => Some(name),
            Err(message) => {
                tracing::error!(%message, "backup before update failed");
                state
                    .auth
                    .audit()
                    .log(
                        &who,
                        "system.update_start",
                        Some(&release.version),
                        Outcome::Error,
                        json!({"stage": "backup", "error": message}),
                    )
                    .await;
                return Err(error(
                    StatusCode::CONFLICT,
                    "backup_failed",
                    Some(&format!(
                        "the backup before the update failed ({message}); fix that or update without a backup"
                    )),
                ));
            }
        }
    };
    let (code, answer) = match updates.updater_start(&release.version).await {
        Ok(reply) => reply,
        Err(reason) => {
            // The backup is already written; the failed hand-over belongs in the log as well.
            state
                .auth
                .audit()
                .log(
                    &who,
                    "system.update_start",
                    Some(&release.version),
                    Outcome::Error,
                    json!({
                        "stage": "updater",
                        "error": reason,
                        "from": updates.build().version,
                        "to": release.version,
                        "backup": backup_name,
                    }),
                )
                .await;
            return Err(unavailable(&reason));
        }
    };
    let outcome = if (200..300).contains(&code) {
        Outcome::Ok
    } else {
        Outcome::Error
    };
    state
        .auth
        .audit()
        .log(
            &who,
            "system.update_start",
            Some(&release.version),
            outcome,
            json!({
                "from": updates.build().version,
                "to": release.version,
                "backup": backup_name,
                "skipped_backup": req.skip_backup,
                "updater_status": code,
            }),
        )
        .await;
    match code {
        200..=299 => Ok(json_reply(
            StatusCode::ACCEPTED,
            &json!({"v": 1, "job": answer, "backup": backup_name}),
        )),
        409 => Err(conflict("busy", "an update is already running")),
        _ => {
            let message = answer
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the updater refused the request");
            Err(error(
                StatusCode::BAD_GATEWAY,
                "updater_failed",
                Some(message),
            ))
        }
    }
}

/// `GET /api/v1/admin/updates/job`: progress of the updater's current or last job.
pub(super) async fn job(State(state): State<AdminState>) -> Response {
    flatten(job_inner(&state).await)
}

async fn job_inner(state: &AdminState) -> Reply {
    if !state.updates.updater_configured() {
        return Ok(json_reply(StatusCode::OK, &json!({"v": 1, "job": null})));
    }
    match state.updates.updater_job().await {
        Ok(job) => Ok(json_reply(StatusCode::OK, &json!({"v": 1, "job": job}))),
        Err(reason) => Err(error(
            StatusCode::BAD_GATEWAY,
            "updater_unavailable",
            Some(&reason),
        )),
    }
}
