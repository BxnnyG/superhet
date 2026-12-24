//! Band survey in the worker (`docs/band-survey.md`, ADR-0036): folds the daemons' reports into
//! the survey tables, starts and stops the surveys by their schedule and prunes the heat map.
//!
//! The daemon decides *whether* it may sweep (idle device, no user); the worker only decides
//! *when the admin wants one to run*. A survey the admin started by hand is left alone: the
//! worker stops only what it started itself.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_nats::Client;
use futures_util::StreamExt;
use serde_json::{Value, json};
use superhet_bus::subjects;
use superhet_db::PgPool;
use superhet_db::decoder_events::{self, NewEvent};
use superhet_db::survey::NewChannel;
use superhet_survey::{Config, Report, Settings};

/// Environment variable: days the frequency x time view is kept (`0` = forever).
pub const ENV_RETENTION_DAYS: &str = "SUPERHET_SURVEY_RETENTION_DAYS";
/// Default for [`ENV_RETENTION_DAYS`].
pub const DEFAULT_RETENTION_DAYS: u32 = 30;

const RECONCILE_EVERY: Duration = Duration::from_secs(30);
const PRUNE_EVERY: Duration = Duration::from_secs(6 * 3600);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);

/// Days from the environment value.
///
/// # Errors
/// A message if it is not a number of days (0..=36500).
pub fn retention_days(value: Option<&str>) -> Result<u32, String> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(DEFAULT_RETENTION_DAYS),
        Some(v) => v
            .parse::<u32>()
            .ok()
            .filter(|d| *d <= 36_500)
            .ok_or_else(|| format!("{ENV_RETENTION_DAYS} must be a number of days (0..=36500)")),
    }
}

/// Device id from `sh.v1.dev.<dev>.survey.report`.
#[must_use]
pub fn subject_device(subject: &str) -> Option<&str> {
    let parts: Vec<&str> = subject.split('.').collect();
    match parts.as_slice() {
        ["sh", "v1", "dev", dev, "survey", "report"] if !dev.is_empty() && dev.len() <= 64 => {
            Some(dev)
        }
        _ => None,
    }
}

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

async fn control(client: &Client, device: &str, action: &str, body: &Value) -> Option<Value> {
    let subject = subjects::ctl_survey(device, action).ok()?;
    let reply = tokio::time::timeout(
        REQUEST_TIMEOUT,
        client.request(subject, body.to_string().into()),
    )
    .await
    .ok()?
    .ok()?;
    serde_json::from_slice(&reply.payload).ok()
}

/// Whether the daemon of `device` reports a survey that is running or waiting.
async fn is_active(client: &Client, device: &str) -> Option<bool> {
    let reply = control(client, device, "status", &json!({"v": 1})).await?;
    if reply["ok"] != true {
        return None;
    }
    Some(matches!(
        reply["state"]["survey"]["state"].as_str(),
        Some("running" | "waiting")
    ))
}

async fn start(client: &Client, device: &str, config: &Config) -> bool {
    let reply = control(client, device, "start", &json!({"v": 1, "config": config})).await;
    let ok = reply.as_ref().is_some_and(|r| r["ok"] == true);
    if !ok {
        tracing::warn!(device, "survey start refused or unanswered");
    }
    ok
}

/// `source` of the rows that announce new transmitters.
pub const SOURCE: &str = "survey";
/// `kind` of the rows that announce new transmitters (a notification rule matches on it).
pub const KIND_NEW_CHANNEL: &str = "survey.new-channel";

fn mhz(freq_hz: i64) -> String {
    let text = format!("{:.6}", freq_hz as f64 / 1e6);
    let text = text.trim_end_matches('0');
    format!("{} MHz", text.trim_end_matches('.'))
}

/// The service range a frequency lies in, narrowest first (`"POCSAG paging"`, `"70 cm amateur"`),
/// empty when the band plan knows none.
fn band_of(freq_hz: i64) -> String {
    let Ok(hz) = u64::try_from(freq_hz) else {
        return String::new();
    };
    superhet_survey::bandplan::covering(hz)
        .min_by_key(|e| e.hi_hz() - e.lo_hz())
        .map(|e| e.label.clone())
        .unwrap_or_default()
}

/// The decoder-history row that announces a newly found channel. It carries the classification
/// and nothing from inside a transmission; notification rules match on `data.class`,
/// `data.band` or `freq_hz` (`docs/notifications.md`).
#[must_use]
pub fn new_channel_event(device: &str, c: &NewChannel) -> NewEvent {
    let band = band_of(c.freq_hz);
    NewEvent {
        ts_ms: c.ts_ms,
        device: device.to_owned(),
        vfo: None,
        freq_hz: Some(c.freq_hz),
        mode: None,
        kind: KIND_NEW_CHANNEL.to_owned(),
        source: SOURCE.to_owned(),
        value: format!(
            "New transmitter {}: {} ({:.0} %)",
            mhz(c.freq_hz),
            c.label,
            f64::from(c.confidence) * 100.0
        ),
        meta: json!({
            "channel_id": c.id,
            "class": c.class,
            "label": c.label,
            "band": band,
            "confidence": c.confidence,
            "bandwidth_hz": c.bandwidth_hz,
            "peak_dbfs": c.peak_db,
        }),
    }
}

/// Store and announce the events of channels a report created, those that are news (see
/// [`NewChannel::announce`]).
async fn announce_new(pool: &PgPool, client: &Client, device: &str, found: &[NewChannel]) {
    for channel in found.iter().filter(|c| c.announce) {
        let new = new_channel_event(device, channel);
        match decoder_events::insert(pool, &new).await {
            Ok(stored) => {
                if let Ok(subject) = subjects::decoder_events(device) {
                    let payload = stored.to_json().to_string();
                    if let Err(err) = client.publish(subject, payload.into()).await {
                        tracing::debug!(%err, "survey event announce failed");
                    }
                }
            }
            Err(err) => tracing::warn!(%err, "storing a new-channel event failed"),
        }
    }
}

/// What the scheduler does with one device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Start,
    Stop,
    Nothing,
}

/// `due` from [`Settings::due`]; `timed`: the schedule has windows; `active`: the daemon surveys;
/// `ours`: this worker started it; `changed`: its configuration differs from the saved one. A timed
/// schedule stops a survey outside its windows whoever started it (console, an earlier worker).
fn decide(due: Option<bool>, timed: bool, active: bool, ours: bool, changed: bool) -> Action {
    match due {
        None => Action::Nothing,
        Some(true) if !active || changed => Action::Start,
        Some(false) if active && (ours || timed) => Action::Stop,
        Some(_) => Action::Nothing,
    }
}

/// Starts and stops the surveys by their schedule.
#[derive(Default)]
struct Scheduler {
    /// Devices whose survey the worker started, with the configuration it started.
    started: HashMap<String, Config>,
}

impl Scheduler {
    async fn reconcile(&mut self, pool: &PgPool, client: &Client) {
        let rows = match superhet_db::survey::list_settings(pool).await {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(%err, "survey settings unreadable");
                return;
            }
        };
        let rows: Vec<(String, Settings)> = rows
            .into_iter()
            .filter_map(|(d, v)| serde_json::from_value(v).ok().map(|s| (d, s)))
            .collect();
        let zones: Vec<String> = rows
            .iter()
            .filter_map(|(_, s)| s.schedule.time_zone().map(str::to_owned))
            .collect();
        let offsets = match superhet_db::notifications::zone_offsets(pool, &zones).await {
            Ok(offsets) => offsets,
            Err(err) => {
                tracing::warn!(%err, "time zone offsets unreadable");
                return;
            }
        };
        let mut seen = HashSet::new();
        for (device, settings) in rows {
            seen.insert(device.clone());
            let offset = settings
                .schedule
                .time_zone()
                .and_then(|z| offsets.get(z))
                .map(|s| s / 60);
            let due = settings.due(now_s(), offset);
            let timed = settings.schedule.is_timed();
            let ours = self.started.contains_key(&device);
            if due.is_none() || (due == Some(false) && !ours && !timed) {
                continue;
            }
            let Some(active) = is_active(client, &device).await else {
                continue; // device offline
            };
            let changed = self
                .started
                .get(&device)
                .is_some_and(|c| *c != settings.config);
            match decide(due, timed, active, ours, changed) {
                Action::Start => {
                    if start(client, &device, &settings.config).await {
                        tracing::info!(device, "survey started by schedule");
                        self.started.insert(device, settings.config);
                    }
                }
                Action::Stop => {
                    let _ = control(client, &device, "stop", &json!({"v": 1})).await;
                    tracing::info!(device, "survey stopped by schedule");
                    self.started.remove(&device);
                }
                Action::Nothing => {
                    if due == Some(false) {
                        self.started.remove(&device);
                    }
                }
            }
        }
        self.started.retain(|d, _| seen.contains(d));
    }
}

/// Run until `shutdown` resolves.
pub async fn run(
    pool: PgPool,
    client: Client,
    retention_days: u32,
    shutdown: impl std::future::Future<Output = ()>,
) {
    let Ok(mut reports) = client.subscribe(subjects::ALL_SURVEY_REPORTS).await else {
        tracing::error!("cannot subscribe to survey reports");
        return;
    };
    let mut scheduler = Scheduler::default();
    let mut reconcile = tokio::time::interval(RECONCILE_EVERY);
    reconcile.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut prune = tokio::time::interval(PRUNE_EVERY);
    tokio::pin!(shutdown);
    tracing::info!(retention_days, "band survey aggregation running");
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            Some(message) = reports.next() => {
                let Some(device) = subject_device(message.subject.as_str()) else { continue };
                let Ok(report) = serde_json::from_slice::<Report>(&message.payload) else {
                    tracing::debug!(device, "malformed survey report dropped");
                    continue;
                };
                if !report.is_sane() {
                    tracing::debug!(device, "implausible survey report dropped");
                    continue;
                }
                match superhet_db::survey::ingest(&pool, device, &report).await {
                    Ok(found) => announce_new(&pool, &client, device, &found).await,
                    Err(err) => tracing::warn!(device, %err, "storing a survey report failed"),
                }
            }
            _ = reconcile.tick() => scheduler.reconcile(&pool, &client).await,
            _ = prune.tick() => {
                if retention_days > 0 {
                    match superhet_db::survey::prune(&pool, i64::from(retention_days)).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(rows = n, "old survey heat map rows removed"),
                        Err(err) => tracing::warn!(%err, "pruning the survey heat map failed"),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_channel_becomes_a_rule_matchable_event_without_content() {
        let event = new_channel_event(
            "dev0",
            &NewChannel {
                id: 12,
                freq_hz: 466_075_000,
                bandwidth_hz: 12_500,
                class: "pocsag".into(),
                label: "POCSAG paging".into(),
                confidence: 0.85,
                peak_db: -41.5,
                ts_ms: 1_760_000_000_000,
                announce: true,
            },
        );
        assert_eq!(event.source, SOURCE);
        assert_eq!(event.kind, KIND_NEW_CHANNEL);
        assert!(decoder_events::is_plugin_kind(&event.kind));
        assert_eq!(event.freq_hz, Some(466_075_000));
        assert_eq!(
            event.value,
            "New transmitter 466.075 MHz: POCSAG paging (85 %)"
        );
        assert_eq!(event.meta["class"], "pocsag");
        assert_eq!(event.meta["channel_id"], 12);
        assert!(event.meta["band"].as_str().is_some_and(|b| !b.is_empty()));
        // The context a notification rule sees: `data` is the meta object.
        let ctx = superhet_notify::rule::context(&json!({"meta": event.meta}));
        assert_eq!(ctx["data"]["class"], "pocsag");
    }

    #[test]
    fn a_timed_schedule_stops_surveys_this_worker_did_not_start() {
        // After a console Start or a worker restart: active, not ours, outside the window.
        assert_eq!(decide(Some(false), true, true, false, false), Action::Stop);
        // Without windows only what the worker started is stopped.
        assert_eq!(
            decide(Some(false), false, true, false, false),
            Action::Nothing
        );
        assert_eq!(decide(Some(false), false, true, true, false), Action::Stop);
        assert_eq!(decide(None, false, true, true, false), Action::Nothing);
        assert_eq!(decide(Some(true), true, false, false, false), Action::Start);
        assert_eq!(
            decide(Some(true), true, true, false, false),
            Action::Nothing
        );
    }

    #[test]
    fn subject_and_retention_parsing() {
        assert_eq!(subject_device("sh.v1.dev.dev0.survey.report"), Some("dev0"));
        assert_eq!(subject_device("sh.v1.dev.dev0.scanner.hit"), None);
        assert_eq!(subject_device("sh.v1.dev..survey.report"), None);
        assert_eq!(retention_days(None), Ok(30));
        assert_eq!(retention_days(Some("0")), Ok(0));
        assert!(retention_days(Some("-1")).is_err());
        assert!(retention_days(Some("99999")).is_err());
    }
}
