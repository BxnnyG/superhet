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
        let mut seen = HashSet::new();
        for (device, value) in rows {
            seen.insert(device.clone());
            let Ok(settings) = serde_json::from_value::<Settings>(value) else {
                continue;
            };
            let due = if settings.enabled {
                settings.schedule.due(now_s())
            } else {
                Some(false)
            };
            match due {
                None => {} // manual: hands off
                Some(true) => {
                    let Some(active) = is_active(client, &device).await else {
                        continue; // device offline
                    };
                    let changed = self
                        .started
                        .get(&device)
                        .is_some_and(|c| *c != settings.config);
                    if (!active || changed) && start(client, &device, &settings.config).await {
                        tracing::info!(device, "survey started by schedule");
                        self.started.insert(device, settings.config);
                    }
                }
                Some(false) if self.started.remove(&device).is_some() => {
                    let _ = control(client, &device, "stop", &json!({"v": 1})).await;
                    tracing::info!(device, "survey stopped by schedule");
                }
                Some(false) => {}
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
                if let Err(err) = superhet_db::survey::ingest(&pool, device, &report).await {
                    tracing::warn!(device, %err, "storing a survey report failed");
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
