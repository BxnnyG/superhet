//! `docker stop` sends SIGTERM: both services must exit cleanly, and the api must first close
//! the files of running recordings. Real NATS, PostgreSQL and binaries (file device). Skipped
//! unless `SUPERHET_TEST_NATS_URL` and `DATABASE_URL` are set; needs `cargo build -p
//! superhet-sdrd`.

#![cfg(unix)]

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Proc, free_port, http_async, spawn_api, wait_ready};
use serde_json::{Value, json};

const RATE: u32 = 1_024_000;
const CENTER: u64 = 433_920_000;
/// The grace period of `docker stop` without `stop_grace_period`.
const GRACE: Duration = Duration::from_secs(10);

fn terminate(process: &mut Proc) {
    let pid = process.0.id().to_string();
    let sent = Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("kill");
    assert!(sent.success());
    let deadline = Instant::now() + GRACE;
    loop {
        if let Some(status) = process.0.try_wait().expect("wait") {
            assert!(status.success(), "not a clean exit: {status}");
            return;
        }
        assert!(Instant::now() < deadline, "still running after SIGTERM");
        std::thread::sleep(Duration::from_millis(50));
    }
}

async fn call(
    port: u16,
    method: &'static str,
    path: &str,
    cookie: &str,
    body: Option<Value>,
) -> Value {
    let text = body.map(|b| b.to_string()).unwrap_or_default();
    let headers = vec![
        ("Cookie".to_owned(), cookie.to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let reply = http_async(port, method, path.to_owned(), headers, text).await;
    assert!(
        (200..300).contains(&reply.status),
        "{method} {path}: {reply:?}"
    );
    reply.json()
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_closes_running_recordings_and_exits_cleanly() {
    let Ok(url) = std::env::var("SUPERHET_TEST_NATS_URL") else {
        eprintln!("SUPERHET_TEST_NATS_URL not set; skipping");
        return;
    };
    let Some(db) = common::TestDb::create("term").await else {
        return;
    };
    let pid = std::process::id();
    let device = format!("term{pid}");
    let dir = std::env::temp_dir().join(format!("superhet-api-term-{pid}"));
    std::fs::create_dir_all(&dir).expect("dir");
    let tone = dir.join("tone.cu8");
    std::fs::write(&tone, vec![127u8; 2 * 8 * 4096]).expect("fixture");

    let sdrd_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_superhet-api"))
        .with_file_name("superhet-sdrd");
    assert!(
        sdrd_bin.exists(),
        "{} not found: run `cargo build -p superhet-sdrd`",
        sdrd_bin.display()
    );
    let sdrd_port = free_port();
    let mut sdrd = Proc(
        Command::new(sdrd_bin)
            .env("SUPERHET_LISTEN", format!("127.0.0.1:{sdrd_port}"))
            .env("SUPERHET_NATS_URL", &url)
            .env("SUPERHET_DEVICE_ID", &device)
            .env(
                "SUPERHET_DEVICE",
                format!(
                    "file:{}?format=cu8&rate={RATE}&freq={CENTER}&block=4096",
                    tone.display()
                ),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sdrd"),
    );
    let recordings = dir.join("recordings");
    let (mut api, port) = spawn_api(&db.url, |command| {
        command
            .env("SUPERHET_NATS_URL", &url)
            .env("SUPERHET_RECORDINGS_DIR", &recordings)
            .env("SUPERHET_DISK_RESERVE_MB", "0");
    });
    wait_ready(sdrd_port, "sdrd").await;
    wait_ready(port, "api").await;
    let cookie = common::setup_admin(port);

    let base = format!("/api/v1/devices/{device}");
    let vfo = call(
        port,
        "POST",
        &format!("{base}/vfos"),
        &cookie,
        Some(json!({"v": 1, "freq_hz": CENTER, "mode": "nfm"})),
    )
    .await;
    let vfo_id = vfo["vfo"]["id"].as_u64().expect("vfo id");
    call(
        port,
        "POST",
        &format!("{base}/recordings"),
        &cookie,
        Some(json!({"kind": "audio", "vfo": vfo_id})),
    )
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;

    terminate(&mut api);
    terminate(&mut sdrd);

    let pool = db.pool().await;
    let (state, duration_ms, meta, stem): (String, i64, String, String) =
        sqlx::query_as("SELECT state, duration_ms, meta::text, stem FROM superhet.recordings")
            .fetch_one(&pool)
            .await
            .expect("row");
    assert_eq!(state, "done");
    assert!(duration_ms > 500, "{duration_ms}");
    let meta: Value = serde_json::from_str(&meta).expect("meta");
    assert_eq!(meta["end_reason"], "shutdown");
    let bytes = std::fs::read(recordings.join("audio").join(format!("{stem}.ogg"))).expect("file");
    let file = superhet_recording::ogg::parse(&bytes).expect("valid ogg");
    assert!(file.ended, "the last page closes the stream");
    pool.close().await;
    let _ = std::fs::remove_dir_all(dir);
}
