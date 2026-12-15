//! End-to-end tests of the admin decoder history (ADR-0035): the real `superhet-api` binary on a
//! real PostgreSQL (needs `DATABASE_URL`; skipped otherwise). No NATS involved.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value, json};
use superhet_db::decoder_events::{self, NewEvent};

const POCSAG: &str = "org.superhet.decoder.pocsag";
const ADSB: &str = "org.superhet.decoder.adsb";
const AIS: &str = "org.superhet.decoder.ais";
const BASE: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

#[allow(clippy::too_many_arguments)]
fn ev(
    ts_ms: i64,
    device: &str,
    vfo: i32,
    freq: i64,
    source: &str,
    kind: &str,
    value: &str,
    data: Value,
) -> NewEvent {
    NewEvent {
        ts_ms,
        device: device.into(),
        vfo: Some(vfo),
        freq_hz: Some(freq),
        mode: None,
        kind: kind.into(),
        source: source.into(),
        value: value.into(),
        meta: json!({"instance": "i1", "data": data}),
    }
}

fn get(port: u16, cookie: &str, path: &str) -> Reply {
    req(port, "GET", path, Some(cookie), None)
}

fn values(reply: &Reply) -> Vec<String> {
    reply.json()["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|e| e["value"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// Wait for the audit row an export writes once its stream has ended.
fn finished_audit(port: u16, admin: &str, rows: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let events = audit(port, admin, "action=decoder_history.export.finished");
        if let Some(e) = events.iter().find(|e| {
            e["details"]["rows"] == json!(rows) && e["details"]["complete"] == json!(true)
        }) {
            return e.clone();
        }
        assert!(
            Instant::now() < deadline,
            "no finished audit row: {events:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_history_filters_pages_exports_and_audits() {
    let Some(db) = TestDb::create("dhist_api").await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let (api, port) = spawn_api(&db.url, |_| {});
    wait_ready(port, "api").await;
    let admin = setup_admin(port);
    let _keep = &api;
    let operator = make_user(port, &admin, "olga", "operator");
    let listener = make_user(port, &admin, "lena", "listener");
    enable_guests(port, &admin, json!({}));
    let guest = guest_session(port);

    let paths = [
        "/api/v1/admin/decoder-history",
        "/api/v1/admin/decoder-history/overview",
        "/api/v1/admin/decoder-history/stats",
        "/api/v1/admin/decoder-history/export.csv",
        "/api/v1/admin/decoder-history/export.jsonl",
        "/api/v1/admin/decoder-history/1",
    ];
    for path in paths {
        assert_eq!(http(port, "GET", path, &[], "").status, 401, "{path}");
        let mut others = vec![&operator, &listener];
        others.extend(guest.as_ref());
        for cookie in others {
            assert_eq!(get(port, cookie, path).status, 403, "{path}");
        }
    }

    // Five days of a POCSAG decoder on two devices, plus other plugins.
    let pool = db.pool().await;
    let mut expected_pocsag = 0;
    for day in 0..5 {
        for n in 0..4 {
            let device = if n % 2 == 0 { "rtl0" } else { "rtl1" };
            let text = format!("page d{day} n{n}");
            decoder_events::insert(
                &pool,
                &ev(
                    BASE + day * DAY + n * 1000,
                    device,
                    i32::try_from(n % 2).expect("vfo"),
                    439_987_500 + n * 25_000,
                    POCSAG,
                    "pocsag.message",
                    &text,
                    json!({"address": 1_000 + n, "message": text}),
                ),
            )
            .await
            .expect("insert");
            expected_pocsag += 1;
        }
    }
    // Five rows with the same millisecond: the cursor must not skip or repeat any of them.
    for n in 0..5 {
        decoder_events::insert(
            &pool,
            &ev(
                BASE + 10 * DAY,
                "rtl0",
                0,
                439_987_500,
                POCSAG,
                "pocsag.message",
                &format!("tie {n}"),
                json!({"address": 7, "message": format!("tie {n}")}),
            ),
        )
        .await
        .expect("insert");
        expected_pocsag += 1;
    }
    for (value, data) in [
        ("=HYPERLINK(\"http://evil\")", json!({"address": 99})),
        ("+1 comma, \"quote\"\nsecond line", json!({"address": 98})),
        ("@SUM(A1)", json!({"address": 97})),
    ] {
        decoder_events::insert(
            &pool,
            &ev(
                BASE + 11 * DAY,
                "rtl0",
                0,
                439_987_500,
                POCSAG,
                "pocsag.message",
                value,
                data,
            ),
        )
        .await
        .expect("insert");
        expected_pocsag += 1;
    }
    decoder_events::insert(
        &pool,
        &ev(
            BASE + 2000,
            "rtl1",
            3,
            1_090_000_000,
            ADSB,
            "adsb.aircraft",
            "DLH123",
            json!({"icao": "3C6444", "callsign": "DLH123"}),
        ),
    )
    .await
    .expect("insert");
    decoder_events::insert(
        &pool,
        &ev(
            BASE + 3000,
            "rtl1",
            4,
            161_975_000,
            AIS,
            "ais.position",
            "211234560",
            json!({"mmsi": 211_234_560, "name": "SEA"}),
        ),
    )
    .await
    .expect("insert");

    // Overview: rows, span, storage, who produced what; retention unknown until the worker
    // reports it.
    let overview = get(port, &admin, "/api/v1/admin/decoder-history/overview").json();
    let total = expected_pocsag + 2;
    assert_eq!(overview["rows"], json!(total));
    assert!(overview["storage_bytes"].as_i64().unwrap_or(0) > 0);
    assert_eq!(overview["oldest_ms"], json!(BASE));
    assert_eq!(overview["retention"], Value::Null);
    let source_count = |s: &str| {
        overview["sources"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["source"] == s))
            .map(|x| x["count"].clone())
    };
    assert_eq!(source_count(POCSAG), Some(json!(expected_pocsag)));
    assert_eq!(source_count(ADSB), Some(json!(1)));
    superhet_db::decoder_history::report_retention(&pool, 30, 2_000_000)
        .await
        .expect("report");
    let overview = get(port, &admin, "/api/v1/admin/decoder-history/overview").json();
    assert_eq!(overview["retention"]["days"], json!(30));
    assert_eq!(
        overview["retention"]["env"],
        json!("SUPERHET_EVENT_RETENTION_DAYS")
    );

    // Keyset paging walks every row exactly once, in both directions.
    for order in ["newest", "oldest"] {
        let mut seen = Vec::new();
        let mut cursor = String::new();
        loop {
            let reply = get(
                port,
                &admin,
                &format!("/api/v1/admin/decoder-history?limit=7&order={order}{cursor}"),
            );
            assert_eq!(reply.status, 200, "{reply:?}");
            for e in reply.json()["events"].as_array().expect("events") {
                seen.push(e["id"].as_i64().expect("id"));
            }
            match reply.json()["next_cursor"].as_str() {
                Some(next) => cursor = format!("&cursor={next}"),
                None => break,
            }
        }
        let mut unique = seen.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            seen.len(),
            usize::try_from(total).expect("total"),
            "{order}"
        );
        assert_eq!(unique.len(), seen.len(), "{order}: no row twice");
    }

    // Filters.
    let list = |query: &str| {
        get(
            port,
            &admin,
            &format!("/api/v1/admin/decoder-history?limit=1000&{query}"),
        )
    };
    assert_eq!(values(&list(&format!("source={ADSB}"))), ["DLH123"]);
    assert_eq!(values(&list("kind=ais.position")), ["211234560"]);
    assert_eq!(
        values(&list("id=3c6444")),
        ["DLH123"],
        "ICAO, case-insensitive"
    );
    assert_eq!(
        values(&list("id=211234560")),
        ["211234560"],
        "MMSI is a JSON number"
    );
    assert_eq!(values(&list("id=98")), ["+1 comma, \"quote\"\nsecond line"]);
    assert_eq!(
        list("id=7").json()["events"].as_array().map(Vec::len),
        Some(5)
    );
    assert_eq!(values(&list("q=SEA%20")).len(), 0);
    assert_eq!(values(&list("q=d3%20n2")), ["page d3 n2"]);
    assert_eq!(
        values(&list(&format!(
            "q=page&dev=rtl1&vfo=1&from={}&to={}",
            BASE,
            BASE + DAY
        )))
        .len(),
        2
    );
    assert_eq!(
        list(&format!(
            "source={POCSAG}&freq_min=440012500&freq_max=440012500&q=page"
        ))
        .json()["events"]
            .as_array()
            .map(Vec::len),
        Some(5)
    );
    for bad in [
        "kind=Bad%21",
        "order=sideways",
        "limit=0",
        "limit=1001",
        "cursor=nope",
        "freq_min=-1",
        "unknown=1",
    ] {
        assert_eq!(list(bad).status, 400, "{bad}");
    }

    // Totals per plugin and day for the current filter.
    let stats = get(port, &admin, "/api/v1/admin/decoder-history/stats").json();
    assert_eq!(stats["total"], json!(total));
    assert_eq!(stats["by_source"][0]["source"], json!(POCSAG));
    assert_eq!(stats["by_source"][0]["count"], json!(expected_pocsag));
    let days = stats["by_day"].as_array().expect("days");
    let day_count = |day: &str, source: &str| {
        days.iter()
            .find(|d| d["day"] == day && d["source"] == source)
            .map(|d| d["count"].clone())
    };
    // BASE is 2023-11-14 22:13:20 UTC: day 0 events fall on the 14th, the rest roll over.
    assert_eq!(day_count("2023-11-14", POCSAG), Some(json!(4)));
    assert_eq!(day_count("2023-11-14", ADSB), Some(json!(1)));
    let filtered = get(
        port,
        &admin,
        &format!("/api/v1/admin/decoder-history/stats?source={ADSB}"),
    )
    .json();
    assert_eq!(filtered["total"], json!(1));

    // Detail with the raw JSON.
    let id = list("id=3c6444").json()["events"][0]["id"]
        .as_i64()
        .expect("id");
    let detail = get(port, &admin, &format!("/api/v1/admin/decoder-history/{id}")).json();
    assert_eq!(detail["event"]["meta"]["data"]["icao"], json!("3C6444"));
    assert_eq!(detail["event"]["time"], json!("2023-11-14T22:13:22.000Z"));
    assert_eq!(
        get(port, &admin, "/api/v1/admin/decoder-history/999999").status,
        404
    );

    // CSV export of the current filter: RFC 4180, formulas defused, optional BOM and delimiter.
    let csv = get(
        port,
        &admin,
        &format!(
            "/api/v1/admin/decoder-history/export.csv?source={POCSAG}&from={}&bom=1",
            BASE + 11 * DAY
        ),
    );
    assert_eq!(csv.status, 200, "{csv:?}");
    assert_eq!(csv.header("content-type"), Some("text/csv; charset=utf-8"));
    assert!(
        csv.header("content-disposition")
            .is_some_and(|v| v.contains("attachment") && v.ends_with(".csv\""))
    );
    assert_eq!(csv.header("cache-control"), Some("no-store"));
    assert!(csv.body.starts_with('\u{feff}'), "BOM requested");
    let text = csv.body.trim_start_matches('\u{feff}');
    assert!(text.starts_with("time,ts_ms,id,device,vfo,freq_hz,source,kind,mode,message,data\r\n"));
    assert!(
        text.contains(",'=HYPERLINK(\"\"http://evil\"\")")
            || text.contains("\"'=HYPERLINK(\"\"http://evil\"\")\"")
    );
    assert!(
        text.contains("\"'+1 comma, \"\"quote\"\"\nsecond line\""),
        "{text}"
    );
    assert!(text.contains(",'@SUM(A1),"));
    assert_eq!(
        text.matches("2023-11-25T22:13:20.000Z").count(),
        3,
        "only the filtered rows"
    );
    let plain = get(
        port,
        &admin,
        &format!("/api/v1/admin/decoder-history/export.csv?source={ADSB}&delimiter=semicolon"),
    );
    assert!(!plain.body.starts_with('\u{feff}'), "no BOM unless asked");
    assert!(plain.body.starts_with("time;ts_ms;id;"));
    assert!(plain.body.contains(";DLH123;"));
    assert_eq!(
        get(
            port,
            &admin,
            "/api/v1/admin/decoder-history/export.csv?delimiter=tab"
        )
        .status,
        400
    );
    finished_audit(port, &admin, 3);
    finished_audit(port, &admin, 1);

    // JSON Lines of everything, oldest first.
    let jsonl = get(port, &admin, "/api/v1/admin/decoder-history/export.jsonl");
    assert_eq!(jsonl.status, 200);
    assert_eq!(jsonl.header("content-type"), Some("application/x-ndjson"));
    let lines: Vec<Value> = jsonl
        .body
        .lines()
        .map(|l| serde_json::from_str(l).expect("one JSON object per line"))
        .collect();
    assert_eq!(lines.len(), usize::try_from(total).expect("total"));
    assert!(
        lines
            .windows(2)
            .all(|w| w[0]["ts_ms"].as_i64() <= w[1]["ts_ms"].as_i64())
    );
    assert_eq!(lines[0]["ts_ms"], json!(BASE));
    finished_audit(port, &admin, u64::try_from(total).expect("total"));

    // Each export is in the audit log with its filter.
    let exports = audit(port, &admin, "action=decoder_history.export");
    assert_eq!(exports.len(), 3, "{exports:?}");
    assert!(
        exports
            .iter()
            .any(|e| e["details"]["filters"]["source"] == json!(POCSAG)
                && e["details"]["format"] == json!("csv")
                && e["details"]["bom"] == json!(true))
    );
}

/// Peak resident memory of a process, from `/proc` (Linux).
fn peak_rss_kb(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .expect("proc status")
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .expect("VmHWM")
}

/// Download `path` without keeping it: returns `(bytes, lines, first bytes)`.
fn stream_download(port: u16, cookie: &str, path: &str) -> (u64, u64, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .expect("timeout");
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie}\r\n\r\n"
    )
    .expect("write");
    let mut buffer = vec![0_u8; 64 * 1024];
    let (mut bytes, mut lines, mut head) = (0_u64, 0_u64, Vec::new());
    let mut in_body = false;
    let mut pending = Vec::new();
    loop {
        let n = stream.read(&mut buffer).expect("read");
        if n == 0 {
            break;
        }
        let chunk = &buffer[..n];
        if !in_body {
            pending.extend_from_slice(chunk);
            let Some(at) = pending.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            assert!(pending.starts_with(b"HTTP/1.0 200") || pending.starts_with(b"HTTP/1.1 200"));
            in_body = true;
            let body_start = at + 4;
            let rest = pending[body_start..].to_vec();
            pending = Vec::new();
            head.extend_from_slice(&rest[..rest.len().min(8)]);
            bytes += rest.len() as u64;
            lines += rest.iter().filter(|b| **b == b'\n').count() as u64;
            continue;
        }
        bytes += chunk.len() as u64;
        lines += chunk.iter().filter(|b| **b == b'\n').count() as u64;
    }
    (bytes, lines, head)
}

/// A 1 million row history must export without the server holding it in memory: the peak
/// resident memory of the API process may not grow with the size of the download.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn export_memory_does_not_grow_with_the_row_count() {
    let Some(db) = TestDb::create("dhist_mem").await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let rows: i64 = std::env::var("EXPORT_TEST_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300_000);
    let pool = db.pool().await;
    superhet_db::migrate(&pool).await.expect("migrate");
    sqlx::query(
        "INSERT INTO superhet.decoder_events (ts, device, vfo, freq_hz, kind, source, value, meta) \
         SELECT to_timestamp(1700000000 + g * 0.5), 'rtl0', 1, 439987500, 'pocsag.message', \
                'org.superhet.decoder.pocsag', 'message ' || g || ' ' || repeat('lorem ipsum ', 8), \
                jsonb_build_object('instance', 'i1', 'ts', g, 'data', jsonb_build_object( \
                    'address', g, 'message', 'message ' || g || ' ' || repeat('lorem ipsum ', 24))) \
         FROM generate_series(1, $1::bigint) AS g",
    )
    .bind(rows)
    .execute(&pool)
    .await
    .expect("bulk insert");
    sqlx::query("ANALYZE superhet.decoder_events")
        .execute(&pool)
        .await
        .expect("analyze");

    let (api, port) = spawn_api(&db.url, |_| {});
    wait_ready(port, "api").await;
    let admin = setup_admin(port);
    let pid = api.0.id();
    let path = "/api/v1/admin/decoder-history/export.csv?bom=1";

    // Warm up (allocator arenas, connection pool) with a small slice, then take the baseline.
    let small = format!("{path}&from=1700000000000&to=1700000600000");
    let (warm_bytes, _, _) = stream_download(port, &admin, &small);
    assert!(warm_bytes > 0);
    let before = peak_rss_kb(pid);

    let started = Instant::now();
    let (admin2, path2) = (admin.clone(), path.to_owned());
    let (bytes, lines, head) =
        tokio::task::spawn_blocking(move || stream_download(port, &admin2, &path2))
            .await
            .expect("join");
    let after = peak_rss_kb(pid);
    let grown_mb = (after.saturating_sub(before)) / 1024;
    eprintln!(
        "exported {rows} rows, {} MB in {:?}; peak RSS {} MB -> {} MB (+{grown_mb} MB)",
        bytes / 1_000_000,
        started.elapsed(),
        before / 1024,
        after / 1024
    );
    assert_eq!(head.get(..3), Some(&b"\xEF\xBB\xBF"[..]), "BOM first");
    assert_eq!(
        lines,
        u64::try_from(rows).expect("rows") + 1,
        "header + one line per row"
    );
    assert!(bytes > 50_000_000, "the download is large: {bytes} bytes");
    // The whole download is more than 50 MB; holding it would add that much (and more as
    // String/Vec copies). A page of 1000 rows is under 1 MB.
    assert!(
        grown_mb < 24,
        "peak memory grew by {grown_mb} MB while exporting {bytes} bytes"
    );
    finished_audit(port, &admin, u64::try_from(rows).expect("rows"));
}
