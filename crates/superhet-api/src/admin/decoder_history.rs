//! Admin view of the whole decoder history (`/api/v1/admin/decoder-history`, ADR-0035,
//! `docs/api-decoder-history.md`): filtered, keyset-paged, with totals, a detail view and
//! streaming CSV / JSON Lines exports of the current filter.
//!
//! It reads the table the worker fills for the per-user history (`decoder_events`); there is no
//! second store. Unlike that history it is not limited to the devices a user may see, because
//! only admins reach it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use axum::{
    Extension,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use futures_util::stream;
use serde::Deserialize;
use serde_json::{Value, json};
use superhet_bus::audit::Outcome;
use superhet_db::decoder_events::{Event, KINDS, is_plugin_kind};
use superhet_db::decoder_history::{self as history, Filter, Order};
use tokio::sync::OwnedSemaphorePermit;

use super::{AdminState, bad, conflict};
use crate::access::Principal;
use crate::audit::Who;
use crate::auth::{Reply, db_failed, flatten, json_reply};
use crate::decoder_events::iso;

/// Default and largest page.
const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 1000;
/// Rows per query while exporting; also the unit of memory an export holds.
const EXPORT_PAGE: i64 = 1000;
const MAX_TEXT_CHARS: usize = 128;
/// UTF-8 byte order mark, for spreadsheets that otherwise read CSV as a legacy code page.
pub(super) const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Query string of every endpoint here (each ignores what it does not use).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Params {
    /// Comma-separated event types.
    kind: Option<String>,
    /// `core` or a plugin id.
    source: Option<String>,
    dev: Option<String>,
    vfo: Option<u32>,
    from: Option<i64>,
    to: Option<i64>,
    freq_min: Option<i64>,
    freq_max: Option<i64>,
    /// Substring of the message.
    q: Option<String>,
    /// Address, callsign, ICAO, MMSI ... (exact, case-insensitive).
    id: Option<String>,
    /// `newest` (default for lists) or `oldest` (default for exports).
    order: Option<String>,
    limit: Option<i64>,
    cursor: Option<String>,
    /// Exports: `1` writes a UTF-8 byte order mark.
    bom: Option<String>,
    /// CSV exports: `comma` (default) or `semicolon`.
    delimiter: Option<String>,
}

fn text(value: Option<&String>, name: &str) -> Result<Option<String>, Response> {
    let Some(v) = value.map(|v| v.trim()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if v.chars().count() > MAX_TEXT_CHARS {
        return Err(bad(&format!(
            "{name} is limited to {MAX_TEXT_CHARS} characters"
        )));
    }
    Ok(Some(v.to_owned()))
}

impl Params {
    fn filter(&self) -> Result<Filter, Response> {
        let mut kinds: Vec<String> = Vec::new();
        for kind in self.kind.as_deref().unwrap_or("").split(',') {
            let kind = kind.trim();
            if kind.is_empty() {
                continue;
            }
            if !KINDS.contains(&kind) && !is_plugin_kind(kind) {
                return Err(bad("unknown kind"));
            }
            if !kinds.iter().any(|k| k == kind) {
                kinds.push(kind.to_owned());
            }
        }
        let source = text(self.source.as_ref(), "source")?;
        if source.as_deref().is_some_and(|s| {
            !s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        }) {
            return Err(bad("invalid source"));
        }
        let device = text(self.dev.as_ref(), "dev")?;
        if device.as_deref().is_some_and(|d| d.len() > 64) {
            return Err(bad("invalid dev"));
        }
        let vfo = match self.vfo {
            Some(v) => Some(i32::try_from(v).map_err(|_| bad("invalid vfo"))?),
            None => None,
        };
        for f in [self.freq_min, self.freq_max].into_iter().flatten() {
            if !(0..=10_000_000_000_000).contains(&f) {
                return Err(bad("frequencies are in Hz, 0..=10000000000000"));
            }
        }
        Ok(Filter {
            kinds,
            source,
            device,
            vfo,
            from_ms: self.from,
            to_ms: self.to,
            freq_min_hz: self.freq_min,
            freq_max_hz: self.freq_max,
            search: text(self.q.as_ref(), "q")?,
            identifier: text(self.id.as_ref(), "id")?,
        })
    }

    fn order(&self, default: Order) -> Result<Order, Response> {
        match self.order.as_deref() {
            None | Some("") => Ok(default),
            Some("newest" | "desc") => Ok(Order::Newest),
            Some("oldest" | "asc") => Ok(Order::Oldest),
            Some(_) => Err(bad("order must be newest or oldest")),
        }
    }

    /// The filters that are set, for the audit row of an export.
    fn used(&self) -> Value {
        json!({
            "kind": self.kind, "source": self.source, "dev": self.dev, "vfo": self.vfo,
            "from": self.from, "to": self.to, "freq_min": self.freq_min,
            "freq_max": self.freq_max, "q": self.q, "id": self.id,
        })
    }
}

/// `"<ts_ms>.<id>"` of the last row of a page.
fn cursor_of(event: &Event) -> String {
    format!("{}.{}", event.data.ts_ms, event.id)
}

fn parse_cursor(raw: &str) -> Option<(i64, i64)> {
    let (ts, id) = raw.split_once('.')?;
    Some((ts.parse().ok()?, id.parse().ok()?))
}

/// Event JSON with the readable time added.
fn event_json(event: &Event) -> Value {
    let mut value = event.to_json();
    if let Value::Object(map) = &mut value {
        map.insert("time".to_owned(), Value::String(iso(event.data.ts_ms)));
    }
    value
}

pub(super) async fn list(
    State(state): State<AdminState>,
    Query(params): Query<Params>,
) -> Response {
    flatten(list_inner(&state, &params).await)
}

async fn list_inner(state: &AdminState, params: &Params) -> Reply {
    let db = state.auth.db()?;
    let filter = params.filter()?;
    let order = params.order(Order::Newest)?;
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(bad(&format!("limit must be 1..={MAX_LIMIT}")));
    }
    let after = match &params.cursor {
        Some(raw) => Some(parse_cursor(raw).ok_or_else(|| bad("invalid cursor"))?),
        None => None,
    };
    let mut events = history::page(db, &filter, order, after, limit + 1)
        .await
        .map_err(db_failed)?;
    let more = i64::try_from(events.len()).is_ok_and(|n| n > limit);
    events.truncate(usize::try_from(limit).unwrap_or(0));
    let next = if more {
        events.last().map(cursor_of)
    } else {
        None
    };
    Ok(json_reply(
        StatusCode::OK,
        &json!({
            "v": 1,
            "events": events.iter().map(event_json).collect::<Vec<_>>(),
            "next_cursor": next,
        }),
    ))
}

pub(super) async fn stats(
    State(state): State<AdminState>,
    Query(params): Query<Params>,
) -> Response {
    flatten(stats_inner(&state, &params).await)
}

async fn stats_inner(state: &AdminState, params: &Params) -> Reply {
    let db = state.auth.db()?;
    let totals = history::totals(db, &params.filter()?)
        .await
        .map_err(db_failed)?;
    Ok(json_reply(
        StatusCode::OK,
        &json!({
            "v": 1,
            "total": totals.total,
            "by_source": totals.by_source.iter().map(|(source, count, first, last)| json!({
                "source": source, "count": count, "first_ms": first, "last_ms": last,
            })).collect::<Vec<_>>(),
            "by_day": totals.by_day.iter().map(|(day, source, count)| json!({
                "day": day, "source": source, "count": count,
            })).collect::<Vec<_>>(),
        }),
    ))
}

pub(super) async fn overview(State(state): State<AdminState>) -> Response {
    flatten(overview_inner(&state).await)
}

async fn overview_inner(state: &AdminState) -> Reply {
    let db = state.auth.db()?;
    let o = history::overview(db).await.map_err(db_failed)?;
    let retention = history::retention(db).await.map_err(db_failed)?;
    let pairs = |rows: &[(String, i64)], key: &'static str| {
        rows.iter()
            .map(|(name, count)| json!({ key: name, "count": count }))
            .collect::<Vec<_>>()
    };
    Ok(json_reply(
        StatusCode::OK,
        &json!({
            "v": 1,
            "rows": o.rows,
            "oldest_ms": o.oldest_ms,
            "newest_ms": o.newest_ms,
            "storage_bytes": o.storage_bytes,
            "sources": pairs(&o.sources, "source"),
            "devices": pairs(&o.devices, "device"),
            "kinds": pairs(&o.kinds, "kind"),
            // Set by the worker at start-up; the value itself is the environment variable
            // SUPERHET_EVENT_RETENTION_DAYS (0 = keep everything).
            "retention": retention.map(|(days, max_rows)| json!({
                "days": days, "max_rows": max_rows, "env": "SUPERHET_EVENT_RETENTION_DAYS",
            })),
        }),
    ))
}

pub(super) async fn detail(State(state): State<AdminState>, Path(id): Path<i64>) -> Response {
    flatten(detail_inner(&state, id).await)
}

async fn detail_inner(state: &AdminState, id: i64) -> Reply {
    let db = state.auth.db()?;
    let event = history::get(db, id)
        .await
        .map_err(db_failed)?
        .ok_or_else(super::not_found)?;
    Ok(json_reply(
        StatusCode::OK,
        &json!({"v": 1, "event": event_json(&event)}),
    ))
}

// ---------------------------------------------------------------------------------- exports

/// One CSV cell. Text that a spreadsheet would run as a formula (it starts with `=`, `+`, `-`,
/// `@`, tab or CR) gets a leading apostrophe, because the content comes from the air and anybody
/// can transmit it. Quoting follows RFC 4180: a cell with the delimiter, a quote or a line break
/// is wrapped in quotes and its quotes are doubled; line breaks stay inside the cell.
pub(crate) fn csv_cell(raw: &str, delimiter: char) -> String {
    let mut cell = String::with_capacity(raw.len() + 2);
    if raw.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        cell.push('\'');
    }
    cell.push_str(raw);
    if cell.contains([delimiter, '"', '\r', '\n']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

const CSV_COLUMNS: [&str; 11] = [
    "time", "ts_ms", "id", "device", "vfo", "freq_hz", "source", "kind", "mode", "message", "data",
];

fn csv_header(delimiter: char) -> String {
    format!("{}\r\n", CSV_COLUMNS.join(&delimiter.to_string()))
}

fn csv_row(e: &Event, delimiter: char) -> String {
    let d = &e.data;
    let cells = [
        iso(d.ts_ms),
        d.ts_ms.to_string(),
        e.id.to_string(),
        csv_cell(&d.device, delimiter),
        d.vfo.map_or_else(String::new, |v| v.to_string()),
        d.freq_hz.map_or_else(String::new, |f| f.to_string()),
        csv_cell(&d.source, delimiter),
        csv_cell(&d.kind, delimiter),
        csv_cell(d.mode.as_deref().unwrap_or(""), delimiter),
        csv_cell(&d.value, delimiter),
        csv_cell(&d.meta.to_string(), delimiter),
    ];
    let mut line = cells.join(&delimiter.to_string());
    line.push_str("\r\n");
    line
}

fn jsonl_row(e: &Event) -> String {
    let mut line = event_json(e).to_string();
    line.push('\n');
    line
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Csv,
    Jsonl,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Jsonl => "jsonl",
        }
    }
}

/// What the export stream keeps between pages: one page of rows at a time, never the whole
/// result.
struct Export {
    state: AdminState,
    filter: Filter,
    order: Order,
    format: Format,
    delimiter: char,
    /// Bytes still to send before the first page (BOM and CSV header).
    preamble: Option<Vec<u8>>,
    after: Option<(i64, i64)>,
    done: bool,
    /// Shared with the audit guard.
    rows: Arc<AtomicU64>,
    complete: Arc<AtomicBool>,
    _permit: OwnedSemaphorePermit,
    _guard: FinishGuard,
}

/// Writes the closing audit row when an export stream ends or the client goes away (shared with
/// the band survey export).
pub(super) struct FinishGuard {
    pub(super) state: AdminState,
    pub(super) who: Who,
    /// Audit action of the closing row, e.g. `decoder_history.export.finished`.
    pub(super) action: &'static str,
    pub(super) format: &'static str,
    pub(super) rows: Arc<AtomicU64>,
    pub(super) complete: Arc<AtomicBool>,
}

impl Drop for FinishGuard {
    fn drop(&mut self) {
        let (state, who, action, format) = (
            self.state.clone(),
            self.who.clone(),
            self.action,
            self.format,
        );
        let rows = self.rows.load(Ordering::Relaxed);
        let complete = self.complete.load(Ordering::Relaxed);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            state
                .auth
                .audit()
                .log(
                    &who,
                    action,
                    Some(format),
                    if complete {
                        Outcome::Ok
                    } else {
                        Outcome::Error
                    },
                    json!({"format": format, "rows": rows, "complete": complete}),
                )
                .await;
        });
    }
}

impl Export {
    /// The next chunk of the body, `None` at the end. A database failure ends the stream with an
    /// error so the download fails instead of silently ending early.
    async fn next_chunk(&mut self) -> Option<Result<Bytes, std::io::Error>> {
        if let Some(preamble) = self.preamble.take() {
            return Some(Ok(Bytes::from(preamble)));
        }
        if self.done {
            return None;
        }
        let db = self.state.auth.db().ok()?;
        let page = match history::page(db, &self.filter, self.order, self.after, EXPORT_PAGE).await
        {
            Ok(page) => page,
            Err(err) => {
                tracing::warn!(%err, "decoder history export failed");
                self.done = true;
                return Some(Err(std::io::Error::other("database error")));
            }
        };
        if page.len() < usize::try_from(EXPORT_PAGE).unwrap_or(usize::MAX) {
            self.done = true;
            self.complete.store(true, Ordering::Relaxed);
        }
        let last = page.last()?;
        self.after = Some((last.data.ts_ms, last.id));
        self.rows.fetch_add(page.len() as u64, Ordering::Relaxed);
        let mut out = String::new();
        for event in &page {
            match self.format {
                Format::Csv => out.push_str(&csv_row(event, self.delimiter)),
                Format::Jsonl => out.push_str(&jsonl_row(event)),
            }
        }
        Some(Ok(Bytes::from(out)))
    }
}

pub(super) async fn export_csv(
    state: State<AdminState>,
    me: Extension<Principal>,
    params: Query<Params>,
) -> Response {
    flatten(export(state.0, &me.0, &params.0, Format::Csv).await)
}

pub(super) async fn export_jsonl(
    state: State<AdminState>,
    me: Extension<Principal>,
    params: Query<Params>,
) -> Response {
    flatten(export(state.0, &me.0, &params.0, Format::Jsonl).await)
}

async fn export(state: AdminState, me: &Principal, params: &Params, format: Format) -> Reply {
    state.auth.db()?;
    let filter = params.filter()?;
    let order = params.order(Order::Oldest)?;
    let bom = matches!(params.bom.as_deref(), Some("1" | "true"));
    let delimiter = match params.delimiter.as_deref() {
        None | Some("" | "comma") => ',',
        Some("semicolon") => ';',
        Some(_) => return Err(bad("delimiter must be comma or semicolon")),
    };
    let permit = Arc::clone(&state.exports)
        .try_acquire_owned()
        .map_err(|_| {
            conflict(
                "busy",
                "too many exports are running, try again in a moment",
            )
        })?;
    let who = me.who();
    state
        .auth
        .audit()
        .log(
            &who,
            "decoder_history.export",
            Some(format.name()),
            Outcome::Ok,
            json!({
                "format": format.name(), "order": if order == Order::Oldest { "oldest" } else { "newest" },
                "bom": bom, "filters": params.used(),
            }),
        )
        .await;
    let mut preamble = Vec::new();
    if bom && format == Format::Csv {
        preamble.extend_from_slice(BOM);
    }
    if format == Format::Csv {
        preamble.extend_from_slice(csv_header(delimiter).as_bytes());
    }
    let rows = Arc::new(AtomicU64::new(0));
    let complete = Arc::new(AtomicBool::new(false));
    let export = Export {
        state: state.clone(),
        filter,
        order,
        format,
        delimiter,
        preamble: (!preamble.is_empty()).then_some(preamble),
        after: None,
        done: false,
        rows: Arc::clone(&rows),
        complete: Arc::clone(&complete),
        _permit: permit,
        _guard: FinishGuard {
            state,
            who,
            action: "decoder_history.export.finished",
            format: format.name(),
            rows,
            complete,
        },
    };
    let body = Body::from_stream(stream::unfold(export, |mut export| async move {
        let chunk = export.next_chunk().await?;
        Some((chunk, export))
    }));
    let mut response = Response::new(body);
    let (content_type, ext) = match format {
        Format::Csv => ("text/csv; charset=utf-8", "csv"),
        Format::Jsonl => ("application/x-ndjson", "jsonl"),
    };
    let stamp: String = iso(now_ms())
        .chars()
        .filter(char::is_ascii_digit)
        .take(14)
        .collect();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(value) = HeaderValue::from_str(&format!(
        "attachment; filename=\"superhet-decoder-history-{stamp}.{ext}\""
    )) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // A reverse proxy must not buffer a download of millions of rows.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use superhet_db::decoder_events::NewEvent;

    fn event(value: &str) -> Event {
        Event {
            id: 9,
            data: NewEvent {
                ts_ms: 1_700_000_000_123,
                device: "rtl0".into(),
                vfo: Some(1),
                freq_hz: Some(439_987_500),
                mode: None,
                kind: "pocsag.message".into(),
                source: "org.superhet.decoder.pocsag".into(),
                value: value.into(),
                meta: json!({"data": {"address": 1234, "message": value}}),
            },
        }
    }

    #[test]
    fn cells_follow_rfc_4180() {
        assert_eq!(csv_cell("plain", ','), "plain");
        assert_eq!(csv_cell("a,b", ','), "\"a,b\"");
        assert_eq!(csv_cell("a,b", ';'), "a,b");
        assert_eq!(csv_cell("a;b", ';'), "\"a;b\"");
        assert_eq!(csv_cell("say \"hi\"", ','), "\"say \"\"hi\"\"\"");
        // Line breaks are data, so they stay, inside quotes.
        assert_eq!(csv_cell("two\r\nlines", ','), "\"two\r\nlines\"");
        assert_eq!(csv_cell("", ','), "");
    }

    #[test]
    fn cells_that_start_like_a_formula_are_defused() {
        for lead in ["=", "+", "-", "@", "\t", "\r"] {
            let cell = csv_cell(&format!("{lead}1+1"), ',');
            assert!(
                cell.starts_with('\'') || cell.starts_with("\"'"),
                "{lead:?} -> {cell:?}"
            );
        }
        assert_eq!(csv_cell("=1+1", ','), "'=1+1");
        assert_eq!(csv_cell("@SUM(A1)", ','), "'@SUM(A1)");
        // Only the start matters.
        assert_eq!(csv_cell("a=b", ','), "a=b");
    }

    #[test]
    fn rows_have_the_documented_columns() {
        let row = csv_row(&event("=cmd|' /C calc'!A0"), ',');
        assert!(row.starts_with(
            "2023-11-14T22:13:20.123Z,1700000000123,9,rtl0,1,439987500,\
             org.superhet.decoder.pocsag,pocsag.message,,'=cmd"
        ));
        assert!(row.ends_with("\r\n"));
        assert_eq!(csv_header(',').matches(',').count(), CSV_COLUMNS.len() - 1);
        let line = jsonl_row(&event("hi"));
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
        let doc: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(doc["time"], "2023-11-14T22:13:20.123Z");
        assert_eq!(doc["meta"]["data"]["address"], 1234);
    }

    #[test]
    fn filters_are_validated() {
        let ok = Params {
            kind: Some("pocsag.message, dtmf,,dtmf".into()),
            source: Some("org.superhet.decoder.pocsag".into()),
            vfo: Some(2),
            freq_min: Some(1),
            q: Some("  hi ".into()),
            ..Params::default()
        }
        .filter()
        .expect("valid");
        assert_eq!(ok.kinds, ["pocsag.message", "dtmf"]);
        assert_eq!(ok.search.as_deref(), Some("hi"));
        for bad_params in [
            Params {
                kind: Some("Nope!".into()),
                ..Params::default()
            },
            Params {
                source: Some("Org X".into()),
                ..Params::default()
            },
            Params {
                freq_max: Some(-1),
                ..Params::default()
            },
            Params {
                q: Some("x".repeat(129)),
                ..Params::default()
            },
            Params {
                id: Some("x".repeat(129)),
                ..Params::default()
            },
        ] {
            assert!(bad_params.filter().is_err());
        }
        assert!(
            Params {
                order: Some("sideways".into()),
                ..Params::default()
            }
            .order(Order::Newest)
            .is_err()
        );
        assert_eq!(
            Params {
                order: Some("asc".into()),
                ..Params::default()
            }
            .order(Order::Newest)
            .ok(),
            Some(Order::Oldest)
        );
    }

    #[test]
    fn cursors_round_trip() {
        assert_eq!(
            parse_cursor(&cursor_of(&event("x"))),
            Some((1_700_000_000_123, 9))
        );
        for bad in ["", "1", "a.b", "1.2.3", ".5"] {
            assert_eq!(parse_cursor(bad), None, "{bad}");
        }
    }
}
