//! Band survey admin API (`/api/v1/admin/survey/{device}/...`, ADR-0036, `docs/band-survey.md`):
//! settings, start/stop, the channel map, hops, heat map and export. Admin only; the data is
//! aggregated metadata (no IQ, no message content).
//!
//! The daemon does the sweeping (`ctl.survey.*`), the worker folds its reports into the tables
//! and runs the schedule; this edge reads the tables and forwards start/stop.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::{
    Extension,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use futures_util::stream;
use serde_json::{Value, json};
use superhet_bus::{audit::Outcome, subjects};
use superhet_db::survey::{self, ChannelFilter};
use superhet_survey::Settings;

use super::{AdminState, bad, not_found};
use crate::access::Principal;
use crate::auth::{Reply, db_failed, flatten, guard_origin, json_reply, parse_json};
use crate::decoder_events::{csv_field, iso};
use crate::devices::{DevicesState, call_daemon};

/// How often the API tells the daemons which devices have viewers.
const PRESENCE_EVERY: Duration = Duration::from_secs(5);
/// Most rows in an export.
const EXPORT_MAX_ROWS: i64 = 100_000;
/// Rows fetched per query while exporting.
const EXPORT_PAGE: i64 = 2_000;

fn check_device(raw: &str) -> Result<(), Response> {
    if subjects::state_key(raw).is_ok() && raw.len() <= 64 {
        Ok(())
    } else {
        Err(bad("invalid device id"))
    }
}

/// Announce viewers to the daemons: a device somebody watches or listens to is not free for an
/// idle-mode survey. Repeats every few seconds (the daemon forgets after 15 s) and says so once
/// when the last viewer left.
pub fn spawn_presence(devices: DevicesState) {
    tokio::spawn(async move {
        let mut announced: HashSet<String> = HashSet::new();
        let mut tick = tokio::time::interval(PRESENCE_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(client) = devices.nats.clone() else {
                continue;
            };
            let registry = devices.auth.registry();
            for device in registry.devices() {
                let viewers = registry.viewers_on(&device);
                if viewers == 0 && !announced.remove(&device) {
                    continue;
                }
                if viewers > 0 {
                    announced.insert(device.clone());
                }
                let Ok(subject) = subjects::ctl_survey(&device, "presence") else {
                    continue;
                };
                let body = json!({"v": 1, "viewers": viewers}).to_string();
                let _ = client.publish(subject, body.into()).await;
            }
        }
    });
}

fn settings_of(stored: Option<Value>) -> Settings {
    stored
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// The survey part of the device state, or `None` when the daemon is offline.
async fn daemon_status(state: &AdminState, device: &str) -> Option<Value> {
    let subject = subjects::ctl_survey(device, "status").ok()?;
    let reply = call_daemon(&state.devices, subject, br#"{"v":1}"#.to_vec())
        .await
        .ok()?;
    let doc: Value = serde_json::from_slice(&reply).ok()?;
    Some(doc["state"]["survey"].as_object().map_or_else(
        || json!({"state": "off"}),
        |_| doc["state"]["survey"].clone(),
    ))
}

pub(super) async fn overview(
    State(state): State<AdminState>,
    Path(device): Path<String>,
) -> Response {
    flatten(overview_inner(&state, &device).await)
}

async fn overview_inner(state: &AdminState, device: &str) -> Reply {
    check_device(device)?;
    let pool = state.auth.db()?;
    let stored = survey::get_settings(pool, device)
        .await
        .map_err(db_failed)?;
    let saved = stored.is_some();
    let settings = settings_of(stored);
    let status = daemon_status(state, device).await;
    let (_, channels) = survey::channels(
        pool,
        device,
        &ChannelFilter {
            limit: 1,
            ..ChannelFilter::default()
        },
    )
    .await
    .map_err(db_failed)?;
    Ok(json_reply(
        StatusCode::OK,
        &json!({
            "v": 1,
            "device": device,
            "settings": settings,
            "saved": saved,
            "status": status,
            "online": status.is_some(),
            "channels": channels,
        }),
    ))
}

pub(super) async fn put_settings(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Path(device): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    flatten(put_settings_inner(&state, &me, &device, &headers, &body).await)
}

async fn put_settings_inner(
    state: &AdminState,
    me: &Principal,
    device: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    check_device(device)?;
    let settings: Settings = parse_json(headers, body)?;
    settings.validate().map_err(|m| bad(&m))?;
    let pool = state.auth.db()?;
    let value = serde_json::to_value(&settings).map_err(|_| bad("settings not encodable"))?;
    survey::put_settings(pool, device, &value, &me.name)
        .await
        .map_err(db_failed)?;
    state
        .auth
        .audit()
        .log(
            &me.who(),
            "survey.settings",
            Some(device),
            Outcome::Ok,
            json!({
                "enabled": settings.enabled,
                "ranges": settings.config.ranges.len(),
                "exclusions": settings.config.exclusions.len(),
                "mode": settings.config.mode,
            }),
        )
        .await;
    Ok(json_reply(
        StatusCode::OK,
        &json!({"v": 1, "settings": settings}),
    ))
}

/// Enable (`true`) or disable (`false`) the survey and start or stop it right away.
pub(super) async fn start(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Path(device): Path<String>,
    headers: HeaderMap,
) -> Response {
    flatten(switch(&state, &me, &device, &headers, true).await)
}

pub(super) async fn stop(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Path(device): Path<String>,
    headers: HeaderMap,
) -> Response {
    flatten(switch(&state, &me, &device, &headers, false).await)
}

async fn switch(
    state: &AdminState,
    me: &Principal,
    device: &str,
    headers: &HeaderMap,
    on: bool,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    check_device(device)?;
    let pool = state.auth.db()?;
    let mut settings = settings_of(
        survey::get_settings(pool, device)
            .await
            .map_err(db_failed)?,
    );
    if on {
        settings.validate().map_err(|m| bad(&m))?;
    }
    // A scheduled survey is switched with its `enabled` flag, so the worker does not undo a
    // manual stop (or a manual start) at its next round; a manual one is only started here.
    if settings.enabled != on && settings.schedule != superhet_survey::Schedule::Manual {
        settings.enabled = on;
    }
    let value = serde_json::to_value(&settings).map_err(|_| bad("settings not encodable"))?;
    survey::put_settings(pool, device, &value, &me.name)
        .await
        .map_err(db_failed)?;
    state.devices.auth.registry().note_device(device);
    let action = if on { "start" } else { "stop" };
    let subject = subjects::ctl_survey(device, action).map_err(|_| bad("invalid device id"))?;
    let payload = if on {
        json!({"v": 1, "config": settings.config})
    } else {
        json!({"v": 1})
    };
    let reply = call_daemon(&state.devices, subject, payload.to_string().into_bytes())
        .await
        .map_err(|r| *r)?;
    let doc: Value = serde_json::from_slice(&reply).unwrap_or(Value::Null);
    state
        .auth
        .audit()
        .log(
            &me.who(),
            if on { "survey.start" } else { "survey.stop" },
            Some(device),
            Outcome::Ok,
            json!({"schedule": settings.schedule}),
        )
        .await;
    Ok(json_reply(
        StatusCode::OK,
        &json!({"v": 1, "status": doc["state"]["survey"], "settings": settings}),
    ))
}

fn num<T: std::str::FromStr>(
    q: &HashMap<String, String>,
    key: &str,
) -> Result<Option<T>, Response> {
    match q.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => v
            .parse::<T>()
            .map(Some)
            .map_err(|_| bad(&format!("{key} is not a valid number"))),
    }
}

fn filter_of(q: &HashMap<String, String>) -> Result<ChannelFilter, Response> {
    let sort = q.get("sort").map_or("freq", String::as_str);
    if !["freq", "last_seen", "occupancy", "level", "confidence"].contains(&sort) {
        return Err(bad("unknown sort"));
    }
    let hz = |key: &str| -> Result<Option<i64>, Response> {
        Ok(num::<f64>(q, key)?.map(|v| v.round() as i64))
    };
    Ok(ChannelFilter {
        min_hz: hz("min_hz")?,
        max_hz: hz("max_hz")?,
        classes: q
            .get("class")
            .map(|c| {
                c.split(',')
                    .map(str::trim)
                    .filter(|c| !c.is_empty() && c.len() <= 40)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        min_confidence: num(q, "min_confidence")?,
        min_occupancy: num(q, "min_occupancy")?,
        seen_within_s: num(q, "seen_within_s")?,
        query: q.get("q").map(|t| t.chars().take(64).collect()),
        sort: sort.to_owned(),
        desc: q.get("order").is_some_and(|o| o == "desc"),
        limit: num(q, "limit")?.unwrap_or(200),
        offset: num(q, "offset")?.unwrap_or(0),
    })
}

pub(super) async fn channels(
    State(state): State<AdminState>,
    Path(device): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    flatten(channels_inner(&state, &device, &q).await)
}

async fn channels_inner(state: &AdminState, device: &str, q: &HashMap<String, String>) -> Reply {
    check_device(device)?;
    let filter = filter_of(q)?;
    let (list, total) = survey::channels(state.auth.db()?, device, &filter)
        .await
        .map_err(db_failed)?;
    Ok(json_reply(
        StatusCode::OK,
        &json!({"v": 1, "total": total, "channels": list}),
    ))
}

pub(super) async fn channel(
    State(state): State<AdminState>,
    Path((device, id)): Path<(String, i64)>,
) -> Response {
    flatten(channel_inner(&state, &device, id).await)
}

async fn channel_inner(state: &AdminState, device: &str, id: i64) -> Reply {
    check_device(device)?;
    match survey::channel(state.auth.db()?, device, id)
        .await
        .map_err(db_failed)?
    {
        Some(c) => Ok(json_reply(StatusCode::OK, &json!({"v": 1, "channel": c}))),
        None => Err(not_found()),
    }
}

pub(super) async fn delete_channel(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Path((device, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> Response {
    flatten(delete_channel_inner(&state, &me, &device, id, &headers).await)
}

async fn delete_channel_inner(
    state: &AdminState,
    me: &Principal,
    device: &str,
    id: i64,
    headers: &HeaderMap,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    check_device(device)?;
    if !survey::delete_channel(state.auth.db()?, device, id)
        .await
        .map_err(db_failed)?
    {
        return Err(not_found());
    }
    state
        .auth
        .audit()
        .log(
            &me.who(),
            "survey.channel_delete",
            Some(device),
            Outcome::Ok,
            json!({"id": id}),
        )
        .await;
    Ok(json_reply(StatusCode::OK, &json!({"v": 1})))
}

pub(super) async fn hops(State(state): State<AdminState>, Path(device): Path<String>) -> Response {
    flatten(hops_inner(&state, &device).await)
}

async fn hops_inner(state: &AdminState, device: &str) -> Reply {
    check_device(device)?;
    let list = survey::hops(state.auth.db()?, device)
        .await
        .map_err(db_failed)?;
    Ok(json_reply(StatusCode::OK, &json!({"v": 1, "hops": list})))
}

pub(super) async fn heatmap(
    State(state): State<AdminState>,
    Path(device): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    flatten(heatmap_inner(&state, &device, &q).await)
}

async fn heatmap_inner(state: &AdminState, device: &str, q: &HashMap<String, String>) -> Reply {
    check_device(device)?;
    let from = num::<f64>(q, "from_hz")?.map_or(24_000_000, |v| v.round() as i64);
    let to = num::<f64>(q, "to_hz")?.map_or(1_766_000_000, |v| v.round() as i64);
    let hours = num::<i64>(q, "hours")?.unwrap_or(24);
    if from < 0 || to <= from || to - from > 2_000_000_000 {
        return Err(bad("from_hz/to_hz out of range"));
    }
    let rows = survey::heatmap(state.auth.db()?, device, from, to, hours)
        .await
        .map_err(db_failed)?;
    Ok(json_reply(
        StatusCode::OK,
        &json!({
            "v": 1,
            "cell_hz": survey::CELL_HZ,
            "from_hz": from,
            "to_hz": to,
            "cells": rows,
        }),
    ))
}

pub(super) async fn clear(
    State(state): State<AdminState>,
    Extension(me): Extension<Principal>,
    Path(device): Path<String>,
    headers: HeaderMap,
) -> Response {
    flatten(clear_inner(&state, &me, &device, &headers).await)
}

async fn clear_inner(
    state: &AdminState,
    me: &Principal,
    device: &str,
    headers: &HeaderMap,
) -> Reply {
    guard_origin(&state.auth, headers)?;
    check_device(device)?;
    survey::clear(state.auth.db()?, device)
        .await
        .map_err(db_failed)?;
    state
        .auth
        .audit()
        .log(
            &me.who(),
            "survey.clear",
            Some(device),
            Outcome::Ok,
            json!({}),
        )
        .await;
    Ok(json_reply(StatusCode::OK, &json!({"v": 1})))
}

/// Channels as CSV or JSON for download, with the same filters as the list, streamed page by page
/// (at most [`EXPORT_MAX_ROWS`] rows).
pub(super) async fn export(
    State(state): State<AdminState>,
    Path(device): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    flatten(export_inner(&state, &device, &q).await)
}

const CSV_HEADER: &str = "freq_hz,bandwidth_hz,class,label,confidence,occupancy,first_seen,\
last_seen,peak_dbfs,median_dbfs,observations";

fn csv_row(c: &Value) -> String {
    let f = |k: &str| {
        c[k].as_f64()
            .map_or_else(String::new, |v| format!("{v:.3}"))
    };
    let ms = |k: &str| c[k].as_i64().map_or_else(String::new, iso);
    let fields = [
        c["freq_hz"].as_i64().unwrap_or(0).to_string(),
        c["bandwidth_hz"].as_i64().unwrap_or(0).to_string(),
        csv_field(c["class"].as_str().unwrap_or("")),
        csv_field(c["label"].as_str().unwrap_or("")),
        f("confidence"),
        f("occupancy"),
        ms("first_seen_ms"),
        ms("last_seen_ms"),
        f("peak_db"),
        f("median_db"),
        c["observations"].as_i64().unwrap_or(0).to_string(),
    ];
    fields.join(",")
}

struct Export {
    pool: superhet_db::PgPool,
    device: String,
    filter: ChannelFilter,
    csv: bool,
    sent: i64,
    started: bool,
    done: bool,
}

impl Export {
    /// The next piece of the body; a database failure ends the stream with an error.
    async fn next_chunk(&mut self) -> Option<Result<Bytes, std::io::Error>> {
        if self.done {
            return None;
        }
        let mut out = String::new();
        if !self.started {
            self.started = true;
            if self.csv {
                out.push_str(CSV_HEADER);
                out.push('\n');
            } else {
                out.push_str(&format!(
                    "{{\"v\":1,\"device\":{},\"channels\":[",
                    Value::from(self.device.as_str())
                ));
            }
        }
        self.filter.offset = self.sent;
        let page = match survey::channels(&self.pool, &self.device, &self.filter).await {
            Ok((page, _)) => page,
            Err(err) => {
                self.done = true;
                return Some(Err(std::io::Error::other(err.to_string())));
            }
        };
        let last = i64::try_from(page.len()).unwrap_or(0) < EXPORT_PAGE;
        for row in &page {
            if self.csv {
                out.push_str(&csv_row(row));
                out.push('\n');
            } else {
                if self.sent > 0 {
                    out.push(',');
                }
                out.push_str(&row.to_string());
            }
            self.sent += 1;
        }
        if last || self.sent >= EXPORT_MAX_ROWS {
            self.done = true;
            if !self.csv {
                out.push_str("]}");
            }
        }
        Some(Ok(Bytes::from(out)))
    }
}

async fn export_inner(state: &AdminState, device: &str, q: &HashMap<String, String>) -> Reply {
    check_device(device)?;
    let csv = match q.get("format").map_or("csv", String::as_str) {
        "csv" => true,
        "json" => false,
        _ => return Err(bad("format must be csv or json")),
    };
    let mut filter = filter_of(q)?;
    filter.limit = EXPORT_PAGE;
    let pool = state.auth.db()?.clone();
    // One page of rows at a time (like the decoder history export), never the whole map.
    let export = Export {
        pool,
        device: device.to_owned(),
        filter,
        csv,
        sent: 0,
        started: false,
        done: false,
    };
    let (mime, ext) = if csv {
        ("text/csv; charset=utf-8", "csv")
    } else {
        ("application/json", "json")
    };
    let body = Body::from_stream(stream::unfold(export, |mut export| async move {
        let chunk = export.next_chunk().await?;
        Some((chunk, export))
    }));
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"band-survey-{device}.{ext}\""
        ))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_rows_are_formula_safe() {
        let row = csv_row(&json!({
            "freq_hz": 466_075_000, "bandwidth_hz": 12_000, "class": "pocsag",
            "label": "=HYPERLINK(\"x\")", "confidence": 0.8, "occupancy": 0.1,
            "first_seen_ms": 0, "last_seen_ms": 1000, "peak_db": -40.0, "median_db": null,
            "observations": 3
        }));
        assert!(row.contains("'=HYPERLINK"), "{row}");
        assert!(row.starts_with("466075000,12000,pocsag,"));
    }

    #[test]
    fn filters_are_parsed_and_checked() {
        let q: HashMap<String, String> = [
            ("min_hz", "400000000"),
            ("class", "tetra, pocsag"),
            ("sort", "occupancy"),
            ("order", "desc"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .collect();
        let f = filter_of(&q).expect("filter");
        assert_eq!(f.min_hz, Some(400_000_000));
        assert_eq!(f.classes, vec!["tetra", "pocsag"]);
        assert!(f.desc);
        let bad_sort: HashMap<String, String> = [("sort".to_owned(), "x;drop".to_owned())]
            .into_iter()
            .collect();
        assert!(filter_of(&bad_sort).is_err());
        let bad_num: HashMap<String, String> = [("min_hz".to_owned(), "abc".to_owned())]
            .into_iter()
            .collect();
        assert!(filter_of(&bad_num).is_err());
    }
}
