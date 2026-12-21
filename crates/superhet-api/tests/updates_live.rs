//! The update flow of the real `superhet-api` binary on a real PostgreSQL (needs `DATABASE_URL`;
//! skipped otherwise): a mocked release server and a mocked updater (ADR-0037). Covers what the
//! admin may start, what reaches the audit log when the hand-over fails, and which release tags
//! are ever offered.

mod common;

use axum::{
    Json, Router,
    routing::{get, post},
};
use common::*;
use serde_json::{Value, json};

/// Serve `app` on a loopback port from its own thread and runtime, so that the blocking test
/// client can talk to it.
fn serve(app: Router) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            let _ = axum::serve(listener, app).await;
        });
    });
    port
}

fn releases() -> Router {
    Router::new().route(
        "/repo/releases",
        get(|| async {
            Json(json!([
                {"tag_name": "v9.9.9", "name": "Nine", "body": "notes", "prerelease": false, "draft": false},
                // Build metadata is not a valid image tag and never offered.
                {"tag_name": "v10.0.0+build.1", "name": "Plus", "prerelease": false, "draft": false},
                {"tag_name": "v11.0.0;touch", "name": "Shell", "prerelease": false, "draft": false},
            ]))
        }),
    )
}

/// An updater that is healthy but refuses to start anything.
fn refusing_updater() -> Router {
    Router::new()
        .route("/v1/status", get(|| async { Json(json!({"job": null})) }))
        .route(
            "/v1/update",
            post(|| async {
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"message": "docker is not available"})),
                )
            }),
        )
}

fn spawn(db_url: &str, github: u16, updater: u16, backups: &std::path::Path) -> (Proc, u16) {
    spawn_api(db_url, |c| {
        c.env_remove("SUPERHET_NATS_URL");
        c.env(
            "SUPERHET_UPDATE_API_URL",
            format!("http://127.0.0.1:{github}/repo"),
        );
        c.env(
            "SUPERHET_UPDATER_URL",
            format!("http://127.0.0.1:{updater}"),
        );
        c.env("SUPERHET_UPDATER_TOKEN", "live-test-updater-token");
        c.env("SUPERHET_UPDATE_BACKUP_DIR", backups);
    })
}

fn post_json(port: u16, admin: &str, path: &str, body: &Value) -> Reply {
    req(port, "POST", path, Some(admin), Some(body))
}

#[tokio::test(flavor = "multi_thread")]
async fn only_plain_version_tags_are_offered_and_failed_hand_overs_are_audited() {
    let Some(db) = TestDb::create("updates").await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let backups = std::env::temp_dir().join(format!("sh-updates-live-{}", std::process::id()));
    let github = serve(releases());
    let updater = serve(refusing_updater());
    let (_api, port) = spawn(&db.url, github, updater, &backups);
    wait_ready(port, "api").await;
    let admin = setup_admin(port);

    // The check offers 9.9.9 and neither the `+build` tag nor the one with a shell character.
    let checked = post_json(port, &admin, "/api/v1/admin/updates/check", &json!({}));
    assert_eq!(checked.status, 200, "{checked:?}");
    let doc = checked.json();
    assert_eq!(doc["update_available"], true, "{doc}");
    let offered: Vec<&str> = doc["newer"]
        .as_array()
        .expect("newer")
        .iter()
        .filter_map(|r| r["version"].as_str())
        .collect();
    assert_eq!(offered, ["9.9.9"], "{doc}");
    assert_eq!(doc["updater"]["reachable"], true, "{doc}");

    // Anything but the offered version is refused before the updater is asked.
    for version in ["10.0.0+build.1", "1.2.3", "9.9.9;ls"] {
        let reply = post_json(
            port,
            &admin,
            "/api/v1/admin/updates/apply",
            &json!({"version": version}),
        );
        assert_eq!(reply.status, 409, "{version}: {reply:?}");
        assert_eq!(reply.json()["error"], "not_offered");
    }
    assert!(audit(port, &admin, "action=system.update_start").is_empty());

    // The updater answers 500: the admin sees a bad gateway and the audit log an error entry.
    let reply = post_json(
        port,
        &admin,
        "/api/v1/admin/updates/apply",
        &json!({"version": "9.9.9"}),
    );
    assert_eq!(reply.status, 502, "{reply:?}");
    assert_eq!(reply.json()["error"], "updater_failed");
    let event = one(port, &admin, "system.update_start");
    assert_eq!(event["outcome"], "error", "{event}");
    assert_eq!(event["target"], "9.9.9", "{event}");
    // The backup before it was written.
    let written = std::fs::read_dir(&backups)
        .map(|d| d.flatten().count())
        .unwrap_or(0);
    assert_eq!(written, 1, "one pre-update backup in {backups:?}");
    let _ = std::fs::remove_dir_all(&backups);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_updater_that_does_not_answer_is_audited_too() {
    let Some(db) = TestDb::create("updates_down").await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let backups = std::env::temp_dir().join(format!("sh-updates-down-{}", std::process::id()));
    let github = serve(releases());
    // A port nothing listens on.
    let dead = free_port();
    let (_api, port) = spawn(&db.url, github, dead, &backups);
    wait_ready(port, "api").await;
    let admin = setup_admin(port);
    let checked = post_json(port, &admin, "/api/v1/admin/updates/check", &json!({}));
    assert_eq!(checked.json()["updater"]["reachable"], false);
    let reply = post_json(
        port,
        &admin,
        "/api/v1/admin/updates/apply",
        &json!({"version": "9.9.9"}),
    );
    assert_eq!(reply.status, 409, "{reply:?}");
    assert_eq!(reply.json()["error"], "updater_unavailable");
    let event = one(port, &admin, "system.update_start");
    assert_eq!(event["outcome"], "error", "{event}");
    assert_eq!(event["details"]["stage"], "updater", "{event}");
    let _ = std::fs::remove_dir_all(&backups);
}
