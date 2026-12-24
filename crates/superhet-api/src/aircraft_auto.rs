//! Scheduled update of the ADS-B aircraft database (ADR-0035, `docs/plugins-adsb.md`).
//!
//! The admin's "Download" button stays the only way to get the database in the first place. Once a
//! database that came from that download is installed, this module can keep it current: off,
//! weekly or monthly, default weekly (the Mictronics files are rebuilt once a week, so asking more
//! often never finds anything). Every check is a conditional request (`If-None-Match` /
//! `If-Modified-Since`): an unchanged file costs a `304` and nothing is imported. The time of the
//! next check carries a random jitter, failures back off exponentially, and a failed update leaves
//! the installed database and the downloaded archive exactly as they were.
//!
//! State lives in two `settings` documents: [`CONFIG_KEY`] (what the admin chose) and
//! [`STATE_KEY`] (validators, last result, next check), so a restart neither forgets the schedule
//! nor repeats a check.

use std::time::Duration;

use axum::{
    Extension,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use superhet_bus::audit::Outcome;
use superhet_db::{PgPool, adsb, settings};

use crate::access::Principal;
use crate::adsb::{AdsbState, now_ms};
use crate::aircraft_db::{self, Fetched, Validators};
use crate::audit::{ActorKind, Who};
use crate::devices::{failure, guard_mutation, json};

/// `settings` key of the admin's choice.
pub const CONFIG_KEY: &str = "adsb_aircraft_db_auto";
/// `settings` key of the schedule and the last result.
pub const STATE_KEY: &str = "adsb_aircraft_db_auto_state";

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// How often the scheduler looks at the clock (a cheap settings read; nothing is fetched).
const TICK: Duration = Duration::from_secs(300);
/// First delay after a failure; doubled per failure, capped by [`MAX_BACKOFF_MS`].
const BACKOFF_BASE_MS: i64 = HOUR_MS;
const MAX_BACKOFF_MS: i64 = DAY_MS;
/// Spread of the next check after a success: up to this much later than the interval.
const JITTER_MS: i64 = 6 * HOUR_MS;

/// How often the database is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Never on its own.
    Off,
    /// Every 7 days (the upstream file changes once a week).
    Weekly,
    /// Every 30 days.
    Monthly,
}

/// All modes, for the UI.
pub const MODES: [Mode; 3] = [Mode::Off, Mode::Weekly, Mode::Monthly];

impl Mode {
    /// The API name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
        }
    }

    /// Parse an API name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        MODES.into_iter().find(|m| m.name() == name)
    }

    /// Time between checks, `None` when off.
    #[must_use]
    pub fn interval_ms(self) -> Option<i64> {
        match self {
            Self::Off => None,
            Self::Weekly => Some(7 * DAY_MS),
            Self::Monthly => Some(30 * DAY_MS),
        }
    }
}

/// The schedule and the outcome of the last check.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Status {
    /// `ETag` of the downloaded archive.
    pub etag: Option<String>,
    /// `Last-Modified` of the downloaded archive.
    pub last_modified: Option<String>,
    /// When the last check (or manual download) ran, Unix milliseconds.
    pub last_attempt_ms: Option<i64>,
    /// When the database was last confirmed or replaced successfully.
    pub last_success_ms: Option<i64>,
    /// `updated`, `unchanged` or `failed`.
    pub last_result: Option<String>,
    /// Human-readable detail of the last check.
    pub message: String,
    /// Failed checks in a row.
    pub failures: u32,
    /// When the next check is due; `None` = not scheduled yet.
    pub next_run_ms: Option<i64>,
}

impl Status {
    fn validators(&self) -> Validators {
        Validators {
            etag: self.etag.clone(),
            last_modified: self.last_modified.clone(),
        }
    }

    fn set_validators(&mut self, v: Validators) {
        self.etag = v.etag;
        self.last_modified = v.last_modified;
    }
}

/// What the scheduler does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing: off, or no downloaded database to keep current.
    Idle,
    /// Not scheduled yet: store this as the next check and decide again.
    Schedule(i64),
    /// Scheduled for later.
    Wait,
    /// Due.
    Run,
}

/// Decide what to do. `eligible` is whether the installed database came from the download (a
/// file the admin imported is never replaced behind their back). `jitter_ms` is a random spread
/// for a newly computed schedule.
#[must_use]
pub fn plan(
    mode: Mode,
    eligible: bool,
    status: &Status,
    imported_ms: i64,
    now: i64,
    jitter_ms: i64,
) -> Plan {
    let Some(interval) = mode.interval_ms() else {
        return Plan::Idle;
    };
    if !eligible {
        return Plan::Idle;
    }
    match status.next_run_ms {
        None => {
            let from = status.last_attempt_ms.unwrap_or(0).max(imported_ms);
            Plan::Schedule(from + interval + jitter_ms)
        }
        Some(due) if due <= now => Plan::Run,
        Some(_) => Plan::Wait,
    }
}

/// The delay after `failures` failed checks in a row: 1 h, 2 h, 4 h ... capped at a day and at
/// the check interval.
#[must_use]
pub fn backoff_ms(failures: u32, interval_ms: i64) -> i64 {
    let doublings = failures.saturating_sub(1).min(20);
    (BACKOFF_BASE_MS << doublings)
        .min(MAX_BACKOFF_MS)
        .min(interval_ms)
}

/// How a check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Result_ {
    /// A newer database was imported (summary line).
    Updated(String),
    /// The server confirmed the installed copy is current.
    Unchanged,
    /// The check failed; the installed database is untouched.
    Failed(String),
}

/// Record the end of a check and schedule the next one.
pub fn finish(status: &mut Status, mode: Mode, result: &Result_, now: i64, jitter_ms: i64) {
    let interval = mode.interval_ms().unwrap_or(7 * DAY_MS);
    status.last_attempt_ms = Some(now);
    match result {
        Result_::Updated(message) => {
            status.last_result = Some("updated".to_owned());
            status.message.clone_from(message);
            status.failures = 0;
            status.last_success_ms = Some(now);
            status.next_run_ms = Some(now + interval + jitter_ms);
        }
        Result_::Unchanged => {
            status.last_result = Some("unchanged".to_owned());
            status.message = "the source has no newer file".to_owned();
            status.failures = 0;
            status.last_success_ms = Some(now);
            status.next_run_ms = Some(now + interval + jitter_ms);
        }
        Result_::Failed(message) => {
            status.last_result = Some("failed".to_owned());
            status.message.clone_from(message);
            status.failures = status.failures.saturating_add(1);
            let delay = backoff_ms(status.failures, interval);
            // A tenth of the delay, so that retries of many installations do not line up.
            status.next_run_ms = Some(now + delay + jitter_ms % (delay / 10 + 1));
        }
    }
}

/// A random number in `0..max`.
fn jitter(max: i64) -> i64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_err() || max <= 0 {
        return 0;
    }
    i64::try_from(u64::from_le_bytes(bytes) % u64::try_from(max).unwrap_or(1)).unwrap_or(0)
}

/// Read the admin's choice, `None` when never set.
pub async fn configured(pool: &PgPool) -> Result<Option<Mode>, superhet_db::Error> {
    Ok(settings::get(pool, CONFIG_KEY)
        .await?
        .and_then(|doc| Mode::parse(doc.get("mode")?.as_str()?)))
}

/// The mode in force: the admin's choice, else weekly when the database was downloaded and off
/// otherwise.
#[must_use]
pub fn effective(configured: Option<Mode>, info: Option<&adsb::DatabaseInfo>) -> Mode {
    configured.unwrap_or_else(|| {
        if info.is_some_and(|i| i.source.origin == "download") {
            Mode::Weekly
        } else {
            Mode::Off
        }
    })
}

/// Read the schedule document (defaults when absent or unreadable).
pub async fn load_status(pool: &PgPool) -> Result<Status, superhet_db::Error> {
    Ok(settings::get(pool, STATE_KEY)
        .await?
        .and_then(|doc| serde_json::from_value(doc).ok())
        .unwrap_or_default())
}

/// Store the schedule document.
pub async fn save_status(pool: &PgPool, status: &Status) -> Result<(), superhet_db::Error> {
    let doc = serde_json::to_value(status).unwrap_or(Value::Null);
    settings::put(pool, STATE_KEY, &doc, "system").await
}

/// Remember the validators of a download the admin started (so the first scheduled check can be
/// conditional) and restart the schedule from it.
pub async fn record_manual_download(pool: &PgPool, validators: Validators, summary: &str) {
    let mut status = load_status(pool).await.unwrap_or_default();
    let now = now_ms();
    status.set_validators(validators);
    status.last_attempt_ms = Some(now);
    status.last_success_ms = Some(now);
    status.last_result = Some("updated".to_owned());
    status.message = format!("downloaded manually: {summary}");
    status.failures = 0;
    status.next_run_ms = None;
    if let Err(err) = save_status(pool, &status).await {
        tracing::warn!(%err, "could not store the aircraft database schedule");
    }
}

/// The schedule starts over (the choice or the database changed).
pub async fn reset_schedule(pool: &PgPool, forget_validators: bool) {
    let mut status = load_status(pool).await.unwrap_or_default();
    status.next_run_ms = None;
    status.failures = 0;
    if forget_validators {
        status.set_validators(Validators::default());
    }
    if let Err(err) = save_status(pool, &status).await {
        tracing::warn!(%err, "could not store the aircraft database schedule");
    }
}

fn system() -> Who {
    Who {
        kind: ActorKind::System,
        id: None,
        name: Some("scheduler".to_owned()),
        role: None,
        ip: None,
        peer: None,
        via: Vec::new(),
        user_agent: None,
    }
}

/// One scheduled check. Returns what it did (`None`: nothing was due).
pub async fn run_due(state: &AdsbState, pool: &PgPool, now: i64) -> Option<Result_> {
    let info = adsb::database_info(pool).await.ok()?;
    let mode = effective(configured(pool).await.ok()?, info.as_ref());
    let mut status = load_status(pool).await.ok()?;
    let eligible = info.as_ref().is_some_and(|i| i.source.origin == "download");
    let imported = info.as_ref().map_or(0, |i| i.imported_ms);
    let mut verdict = plan(mode, eligible, &status, imported, now, jitter(JITTER_MS));
    if let Plan::Schedule(next) = verdict {
        status.next_run_ms = Some(next);
        save_status(pool, &status).await.ok()?;
        verdict = plan(mode, eligible, &status, imported, now, 0);
    }
    if verdict != Plan::Run {
        return None;
    }
    // A manual import in progress wins; try again at the next tick.
    if !state.try_begin("downloading") {
        return None;
    }
    let result = update(state, pool, &mut status).await;
    finish(&mut status, mode, &result, now, jitter(JITTER_MS));
    if let Err(err) = save_status(pool, &status).await {
        tracing::warn!(%err, "could not store the aircraft database schedule");
    }
    let (outcome, details) = match &result {
        Result_::Updated(message) => (
            Outcome::Ok,
            json!({"result": "updated", "summary": message}),
        ),
        Result_::Unchanged => (Outcome::Ok, json!({"result": "unchanged"})),
        Result_::Failed(message) => (
            Outcome::Error,
            json!({"result": "failed", "error": message, "failures": status.failures,
                   "next_run_ms": status.next_run_ms}),
        ),
    };
    state
        .audit_log(
            &system(),
            "adsb.aircraft_db.auto_update",
            Some(mode.name()),
            outcome,
            details,
        )
        .await;
    // Last, so a client that sees the job finish also finds the schedule state and the audit
    // row already written.
    match &result {
        Result_::Updated(message) => state.set_job("done", message, true),
        // The card shows the failure with its next try; the manual job slot stays free.
        Result_::Unchanged | Result_::Failed(_) => state.set_job("idle", "", false),
    }
    Some(result)
}

/// Fetch conditionally and import when the source has something new.
async fn update(state: &AdsbState, pool: &PgPool, status: &mut Status) -> Result_ {
    let validators = status.validators();
    let conditional = (!validators.is_empty()).then_some(&validators);
    let fetched = match aircraft_db::fetch(
        state.url(),
        state.dir(),
        aircraft_db::MAX_DOWNLOAD_BYTES,
        conditional,
    )
    .await
    {
        Ok(fetched) => fetched,
        Err(err) => return Result_::Failed(err.to_string()),
    };
    let (part, received) = match fetched {
        Fetched::NotModified => return Result_::Unchanged,
        Fetched::Downloaded { part, validators } => (part, validators),
    };
    state.set_job("importing", "", false);
    let imported = crate::adsb::import_archive(pool, &part, "download").await;
    match imported {
        Ok(summary) => match aircraft_db::promote(&part, state.dir()).await {
            Ok(_) => {
                status.set_validators(received);
                Result_::Updated(summary)
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&part).await;
                // The database itself was replaced; only the archive copy could not be kept.
                status.set_validators(received);
                Result_::Updated(format!("{summary} (archive not kept: {err})"))
            }
        },
        Err(err) => {
            let _ = tokio::fs::remove_file(&part).await;
            Result_::Failed(err.to_string())
        }
    }
}

/// Start the scheduler. It looks at the schedule every few minutes for as long as the API runs.
pub fn spawn(state: AdsbState, pool: Option<PgPool>) {
    let Some(pool) = pool else { return };
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn(async move {
        // Let the API finish starting before the first look.
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            if let Some(result) = run_due(&state, &pool, now_ms()).await {
                tracing::info!(?result, "aircraft database check finished");
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

// -------------------------------------------------------------------------------- admin API

/// Everything the admin card shows about the schedule.
pub async fn describe(pool: &PgPool) -> Result<Value, superhet_db::Error> {
    let info = adsb::database_info(pool).await?;
    let chosen = configured(pool).await?;
    let mode = effective(chosen, info.as_ref());
    let status = load_status(pool).await?;
    let eligible = info.as_ref().is_some_and(|i| i.source.origin == "download");
    let next = if mode == Mode::Off || !eligible {
        None
    } else {
        status.next_run_ms.or_else(|| {
            mode.interval_ms().map(|i| {
                status
                    .last_attempt_ms
                    .unwrap_or(0)
                    .max(info.as_ref().map_or(0, |d| d.imported_ms))
                    + i
            })
        })
    };
    Ok(json!({
        "v": 1,
        "mode": mode.name(),
        "configured": chosen.map(Mode::name),
        "modes": MODES.iter().map(|m| m.name()).collect::<Vec<_>>(),
        "eligible": eligible,
        "installed": info.is_some(),
        "last_attempt_ms": status.last_attempt_ms,
        "last_success_ms": status.last_success_ms,
        "last_result": status.last_result,
        "message": status.message,
        "failures": status.failures,
        "next_run_ms": next,
        "source_cadence": "The source rebuilds its files once a week.",
    }))
}

fn pool(state: &AdsbState) -> Result<&PgPool, Box<Response>> {
    state.pool().ok_or_else(|| {
        Box::new(failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "no database",
        ))
    })
}

fn internal(err: &dyn std::fmt::Display) -> Box<Response> {
    tracing::error!(%err, "aircraft database schedule error");
    Box::new(failure(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "database error",
    ))
}

/// `GET /api/v1/admin/adsb/aircraft-db/auto`
pub async fn get_auto(State(state): State<AdsbState>) -> Response {
    let result = async {
        let doc = describe(pool(&state)?).await.map_err(|e| internal(&e))?;
        Ok::<_, Box<Response>>(json(StatusCode::OK, doc.to_string()))
    }
    .await;
    result.unwrap_or_else(|r| *r)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutAuto {
    mode: String,
}

/// `PUT /api/v1/admin/adsb/aircraft-db/auto` `{"mode":"off"|"weekly"|"monthly"}`
pub async fn put_auto(
    State(state): State<AdsbState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        guard_mutation(state.devices(), &headers, true)?;
        let request: PutAuto = serde_json::from_slice(&body).map_err(|_| {
            Box::new(failure(
                StatusCode::BAD_REQUEST,
                "invalid",
                "expected {\"mode\":\"off\"|\"weekly\"|\"monthly\"}",
            ))
        })?;
        let mode = Mode::parse(&request.mode).ok_or_else(|| {
            Box::new(failure(
                StatusCode::BAD_REQUEST,
                "invalid",
                "mode must be off, weekly or monthly",
            ))
        })?;
        let pool = pool(&state)?;
        settings::put(
            pool,
            CONFIG_KEY,
            &json!({"mode": mode.name()}),
            &principal.name,
        )
        .await
        .map_err(|e| internal(&e))?;
        reset_schedule(pool, false).await;
        state
            .audit_log(
                &principal.who(),
                "adsb.aircraft_db.auto_config",
                Some(mode.name()),
                Outcome::Ok,
                json!({"mode": mode.name()}),
            )
            .await;
        let doc = describe(pool).await.map_err(|e| internal(&e))?;
        Ok::<_, Box<Response>>(json(StatusCode::OK, doc.to_string()))
    }
    .await;
    result.unwrap_or_else(|r| *r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(next: Option<i64>) -> Status {
        Status {
            next_run_ms: next,
            ..Status::default()
        }
    }

    #[test]
    fn modes_parse_and_have_intervals() {
        for m in MODES {
            assert_eq!(Mode::parse(m.name()), Some(m));
        }
        assert_eq!(
            Mode::parse("daily"),
            None,
            "never more often than the source changes"
        );
        assert_eq!(Mode::Off.interval_ms(), None);
        assert_eq!(Mode::Weekly.interval_ms(), Some(7 * DAY_MS));
        assert!(Mode::Monthly.interval_ms() > Mode::Weekly.interval_ms());
    }

    #[test]
    fn default_is_weekly_only_after_a_download() {
        let info = |origin: &str| adsb::DatabaseInfo {
            source: adsb::Source {
                source: String::new(),
                source_url: String::new(),
                licence: String::new(),
                licence_url: String::new(),
                version: String::new(),
                origin: origin.to_owned(),
            },
            aircraft: 0,
            types: 0,
            operators: 0,
            imported_ms: 0,
        };
        assert_eq!(effective(None, Some(&info("download"))), Mode::Weekly);
        assert_eq!(effective(None, Some(&info("file"))), Mode::Off);
        assert_eq!(effective(None, None), Mode::Off);
        // An explicit choice always wins.
        assert_eq!(
            effective(Some(Mode::Off), Some(&info("download"))),
            Mode::Off
        );
        assert_eq!(effective(Some(Mode::Monthly), None), Mode::Monthly);
    }

    #[test]
    fn plan_follows_mode_eligibility_and_clock() {
        let now = 10 * DAY_MS;
        let idle = status(None);
        assert_eq!(plan(Mode::Off, true, &idle, 0, now, 5), Plan::Idle);
        assert_eq!(plan(Mode::Weekly, false, &idle, 0, now, 5), Plan::Idle);
        // Not scheduled: interval after the later of import and last attempt, plus jitter.
        assert_eq!(
            plan(Mode::Weekly, true, &idle, 2 * DAY_MS, now, 7),
            Plan::Schedule(9 * DAY_MS + 7)
        );
        let tried = Status {
            last_attempt_ms: Some(9 * DAY_MS),
            ..Status::default()
        };
        assert_eq!(
            plan(Mode::Monthly, true, &tried, 2 * DAY_MS, now, 0),
            Plan::Schedule(39 * DAY_MS)
        );
        assert_eq!(
            plan(Mode::Weekly, true, &status(Some(now + 1)), 0, now, 0),
            Plan::Wait
        );
        assert_eq!(
            plan(Mode::Weekly, true, &status(Some(now)), 0, now, 0),
            Plan::Run
        );
    }

    #[test]
    fn failures_back_off_and_a_success_resets() {
        let week = 7 * DAY_MS;
        assert_eq!(backoff_ms(1, week), HOUR_MS);
        assert_eq!(backoff_ms(2, week), 2 * HOUR_MS);
        assert_eq!(backoff_ms(4, week), 8 * HOUR_MS);
        assert_eq!(backoff_ms(30, week), DAY_MS, "capped at a day");
        assert_eq!(backoff_ms(u32::MAX, week), DAY_MS);
        assert_eq!(
            backoff_ms(3, 2 * HOUR_MS),
            2 * HOUR_MS,
            "never beyond the interval"
        );

        let mut s = Status::default();
        let now = 1_000_000;
        finish(
            &mut s,
            Mode::Weekly,
            &Result_::Failed("boom".into()),
            now,
            0,
        );
        assert_eq!((s.failures, s.last_result.as_deref()), (1, Some("failed")));
        assert_eq!(s.next_run_ms, Some(now + HOUR_MS));
        finish(
            &mut s,
            Mode::Weekly,
            &Result_::Failed("boom".into()),
            now,
            0,
        );
        assert_eq!(s.next_run_ms, Some(now + 2 * HOUR_MS));
        assert_eq!(s.last_success_ms, None);
        finish(&mut s, Mode::Weekly, &Result_::Unchanged, now, 123);
        assert_eq!(s.failures, 0);
        assert_eq!(s.next_run_ms, Some(now + week + 123));
        assert_eq!(s.last_success_ms, Some(now));
        finish(
            &mut s,
            Mode::Monthly,
            &Result_::Updated("1 aircraft".into()),
            now,
            0,
        );
        assert_eq!(s.next_run_ms, Some(now + 30 * DAY_MS));
        assert_eq!(s.last_result.as_deref(), Some("updated"));
    }

    #[test]
    fn jitter_stays_in_range() {
        for _ in 0..50 {
            assert!((0..JITTER_MS).contains(&jitter(JITTER_MS)));
        }
        assert_eq!(jitter(0), 0);
    }

    // ---- a scheduled update against a local server and a real database --------------------

    use std::io::Write;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use crate::devices::DevicesState;

    fn archive(version: u32, aircraft: &[(&str, &str)]) -> Vec<u8> {
        let rows: Vec<String> = aircraft
            .iter()
            .map(|(icao, reg)| format!(r#""{icao}": ["{reg}", "A359", "00"]"#))
            .collect();
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut out);
            let options = zip::write::SimpleFileOptions::default();
            for (name, body) in [
                ("aircrafts.json", format!("{{{}}}", rows.join(","))),
                (
                    "types.json",
                    r#"{"A359": ["AIRBUS A-350-900", "L2J", "H"]}"#.to_owned(),
                ),
                (
                    "operators.json",
                    r#"{"DLH": ["Lufthansa", "Germany", "LUFTHANSA"]}"#.to_owned(),
                ),
                ("dbversion.json", format!(r#"{{"version":{version}}}"#)),
                ("LICENSE", "# ODC Attribution License".to_owned()),
            ] {
                zip.start_file(name, options).expect("start");
                zip.write_all(body.as_bytes()).expect("write");
            }
            zip.finish().expect("finish");
        }
        out.into_inner()
    }

    /// What the local "source" serves right now.
    struct Source {
        body: Mutex<Vec<u8>>,
        etag: Mutex<String>,
        broken: AtomicBool,
        requests: AtomicU32,
        conditional: AtomicU32,
    }

    async fn serve(source: Arc<Source>) -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            Router, http::HeaderMap, http::StatusCode, response::IntoResponse, routing::get,
        };
        let app = Router::new().route(
            "/db.zip",
            get(move |headers: HeaderMap| {
                let source = Arc::clone(&source);
                async move {
                    source.requests.fetch_add(1, Ordering::Relaxed);
                    if source.broken.load(Ordering::Relaxed) {
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    }
                    let etag = source.etag.lock().expect("etag").clone();
                    if let Some(sent) = headers.get("if-none-match") {
                        source.conditional.fetch_add(1, Ordering::Relaxed);
                        if sent.to_str().is_ok_and(|v| v == etag) {
                            return StatusCode::NOT_MODIFIED.into_response();
                        }
                    }
                    let body = source.body.lock().expect("body").clone();
                    (
                        [
                            ("etag", etag),
                            ("last-modified", "Mon, 07 Dec 2026 03:00:00 GMT".to_owned()),
                        ],
                        body,
                    )
                        .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{port}/db.zip"), server)
    }

    #[tokio::test]
    async fn scheduled_updates_are_conditional_back_off_and_keep_the_old_data() {
        let Some(admin_url) = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty()) else {
            eprintln!("DATABASE_URL not set; skipping");
            return;
        };
        let admin = superhet_db::connect(&admin_url).await.expect("admin");
        let name = format!("sh_aircraft_auto_{}", std::process::id());
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {name}"
        )))
        .execute(&admin)
        .await
        .expect("drop stale");
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(&admin)
            .await
            .expect("create");
        let (base, _) = admin_url.rsplit_once('/').expect("url");
        let pool = superhet_db::connect(&format!("{base}/{name}"))
            .await
            .expect("connect");
        superhet_db::migrate(&pool).await.expect("migrate");

        let dir = std::env::temp_dir().join(format!("sh-aircraft-auto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let source = Arc::new(Source {
            body: Mutex::new(archive(530, &[("3C6444", "D-AIXA")])),
            etag: Mutex::new("\"v1\"".to_owned()),
            broken: AtomicBool::new(false),
            requests: AtomicU32::new(0),
            conditional: AtomicU32::new(0),
        });
        let (url, server) = serve(Arc::clone(&source)).await;
        let state = AdsbState::new(DevicesState::for_tests(), Some(pool.clone()))
            .with_source(url, dir.join("data"));

        // The admin downloaded once (here: imported with origin "download").
        let seed = dir.join("seed.zip");
        std::fs::write(&seed, archive(500, &[("3C6444", "D-OLD1")])).expect("seed");
        crate::adsb::import_archive(&pool, &seed, "download")
            .await
            .expect("seed import");
        let imported = adsb::database_info(&pool)
            .await
            .expect("info")
            .expect("some")
            .imported_ms;
        let version = || async {
            adsb::database_info(&pool)
                .await
                .expect("info")
                .map(|i| i.source.version)
        };
        assert_eq!(version().await.as_deref(), Some("500"));
        let week = 7 * DAY_MS;
        let t1 = imported + week + JITTER_MS + HOUR_MS;

        // Default weekly: nothing is due right after the download, and the first look only
        // schedules.
        assert_eq!(run_due(&state, &pool, imported + DAY_MS).await, None);
        assert_eq!(
            source.requests.load(Ordering::Relaxed),
            0,
            "nothing fetched before it is due"
        );
        let scheduled = load_status(&pool)
            .await
            .expect("status")
            .next_run_ms
            .expect("scheduled");
        assert!(scheduled >= imported + week && scheduled < imported + week + JITTER_MS);

        // Due, no validators yet: a plain download replaces the old data.
        let result = run_due(&state, &pool, t1).await;
        assert!(matches!(result, Some(Result_::Updated(_))), "{result:?}");
        assert_eq!(version().await.as_deref(), Some("530"));
        let status = load_status(&pool).await.expect("status");
        assert_eq!(status.etag.as_deref(), Some("\"v1\""));
        assert!(status.next_run_ms.is_some_and(|n| n >= t1 + week));
        assert!(dir.join("data").join(aircraft_db::ARCHIVE_NAME).is_file());
        assert!(
            !dir.join("data")
                .join(format!("{}.part", aircraft_db::ARCHIVE_NAME))
                .exists()
        );
        assert_eq!(
            run_due(&state, &pool, t1 + HOUR_MS).await,
            None,
            "not due again"
        );

        // Due again: a conditional request, answered 304, nothing imported.
        let before = adsb::database_info(&pool)
            .await
            .expect("info")
            .expect("some")
            .imported_ms;
        let t2 = t1 + week + JITTER_MS + HOUR_MS;
        assert_eq!(run_due(&state, &pool, t2).await, Some(Result_::Unchanged));
        assert_eq!(source.conditional.load(Ordering::Relaxed), 1);
        let after = adsb::database_info(&pool)
            .await
            .expect("info")
            .expect("some")
            .imported_ms;
        assert_eq!(before, after, "an unchanged source is not imported again");

        // The source breaks: errors back off, and the installed data stays.
        source.broken.store(true, Ordering::Relaxed);
        let t3 = t2 + week + JITTER_MS + HOUR_MS;
        assert!(matches!(
            run_due(&state, &pool, t3).await,
            Some(Result_::Failed(_))
        ));
        let status = load_status(&pool).await.expect("status");
        assert_eq!(
            (status.failures, status.last_result.as_deref()),
            (1, Some("failed"))
        );
        let next = status.next_run_ms.expect("retry scheduled");
        assert!(
            next >= t3 + HOUR_MS && next < t3 + HOUR_MS + HOUR_MS / 10 + 1,
            "{}",
            next - t3
        );
        assert_eq!(
            run_due(&state, &pool, t3 + 30 * 60_000).await,
            None,
            "waits for the backoff"
        );
        let t4 = t3 + 2 * HOUR_MS;
        assert!(matches!(
            run_due(&state, &pool, t4).await,
            Some(Result_::Failed(_))
        ));
        assert_eq!(load_status(&pool).await.expect("status").failures, 2);
        assert_eq!(version().await.as_deref(), Some("530"), "old database kept");
        assert!(
            dir.join("data").join(aircraft_db::ARCHIVE_NAME).is_file(),
            "old archive kept"
        );

        // A broken archive is a failure too, and changes nothing.
        source.broken.store(false, Ordering::Relaxed);
        *source.body.lock().expect("body") = b"not a zip".to_vec();
        *source.etag.lock().expect("etag") = "\"v2\"".to_owned();
        let t5 = t4 + 3 * HOUR_MS;
        assert!(matches!(
            run_due(&state, &pool, t5).await,
            Some(Result_::Failed(_))
        ));
        assert_eq!(version().await.as_deref(), Some("530"));
        assert!(
            !dir.join("data")
                .join(format!("{}.part", aircraft_db::ARCHIVE_NAME))
                .exists()
        );

        // The source recovers with a new file: updated, failures forgotten.
        *source.body.lock().expect("body") =
            archive(531, &[("3C6444", "D-AIXA"), ("A835AF", "N628TS")]);
        let t6 = t5 + 5 * HOUR_MS;
        assert!(matches!(
            run_due(&state, &pool, t6).await,
            Some(Result_::Updated(_))
        ));
        assert_eq!(version().await.as_deref(), Some("531"));
        let status = load_status(&pool).await.expect("status");
        assert_eq!(
            (status.failures, status.etag.as_deref()),
            (0, Some("\"v2\""))
        );

        // Off, or a database that is not from the download: never.
        settings::put(&pool, CONFIG_KEY, &json!({"mode": "off"}), "test")
            .await
            .expect("off");
        assert_eq!(run_due(&state, &pool, t6 + 365 * DAY_MS).await, None);
        settings::put(&pool, CONFIG_KEY, &json!({"mode": "weekly"}), "test")
            .await
            .expect("on");
        crate::adsb::import_archive(&pool, &seed, "file")
            .await
            .expect("file import");
        assert_eq!(run_due(&state, &pool, t6 + 365 * DAY_MS).await, None);
        let described = describe(&pool).await.expect("describe");
        assert_eq!(described["eligible"], json!(false));
        assert_eq!(described["next_run_ms"], Value::Null);

        server.abort();
        pool.close().await;
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE {name} WITH (FORCE)"
        )))
        .execute(&admin)
        .await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
