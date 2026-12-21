//! HTTP side: three authenticated calls and a health probe.
//!
//! `GET /v1/status`, `POST /v1/update {"version":"0.1.0-alpha.5"}`, `GET /v1/job`. Everything
//! under `/v1` needs `Authorization: Bearer <SUPERHET_UPDATER_TOKEN>`.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use superhet_buildinfo::Version;

use crate::Config;
use crate::job::Slot;
use crate::worker;

/// Shared state of the handlers.
pub struct AppState {
    pub config: Config,
    pub slot: Slot,
    token_digest: [u8; 32],
}

impl AppState {
    /// Create the state; the token is kept only as a digest.
    #[must_use]
    pub fn new(config: Config) -> Self {
        let token_digest = Sha256::digest(config.token.as_bytes()).into();
        Self {
            config,
            slot: Slot::default(),
            token_digest,
        }
    }
}

/// The routes.
pub fn router(state: Arc<AppState>) -> Router {
    let v1 = Router::new()
        .route("/v1/status", get(status))
        .route("/v1/update", post(update))
        .route("/v1/job", get(job))
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(state.clone(), authenticate));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(v1)
        .with_state(state)
}

fn failure(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"error": code, "message": message}))).into_response()
}

/// Compare two digests without stopping at the first difference.
fn same_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn authenticate(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let digest: [u8; 32] = Sha256::digest(presented.as_bytes()).into();
    if !same_digest(&digest, &state.token_digest) {
        return failure(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or wrong token",
        );
    }
    next.run(req).await
}

/// A version number the updater accepts: plain `X.Y.Z[-pre]`, no build metadata (not a valid
/// image tag), nothing that could be taken for an option or a path.
#[must_use]
pub fn valid_version(text: &str) -> bool {
    text.len() <= 64
        && !text.starts_with('v')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && Version::parse(text).is_some()
}

async fn status(State(state): State<Arc<AppState>>) -> Response {
    let compose = worker::compose_version(&state.config).await;
    let build = superhet_buildinfo::current();
    Json(json!({
        "v": 1,
        "version": build.version,
        "project": state.config.project,
        "install_dir": state.config.install_dir.display().to_string(),
        "compose": compose.as_ref().ok(),
        "compose_error": compose.as_ref().err(),
        "job": state.slot.snapshot().map(|j| json!({
            "id": j.id, "version": j.version, "state": j.state, "step": j.step,
        })),
    }))
    .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateBody {
    version: String,
}

async fn update(State(state): State<Arc<AppState>>, body: axum::body::Bytes) -> Response {
    let Ok(req) = serde_json::from_slice::<UpdateBody>(&body) else {
        return failure(
            StatusCode::BAD_REQUEST,
            "invalid",
            "expected {\"version\":\"X.Y.Z\"}",
        );
    };
    if !valid_version(&req.version) {
        return failure(
            StatusCode::BAD_REQUEST,
            "invalid",
            "not a release version number",
        );
    }
    let Some(job) = state.slot.begin(&req.version) else {
        return failure(StatusCode::CONFLICT, "busy", "an update is already running");
    };
    tracing::info!(version = %req.version, "update requested");
    tokio::spawn(worker::run(state.clone(), req.version));
    (StatusCode::ACCEPTED, Json(json!(job))).into_response()
}

async fn job(State(state): State<Arc<AppState>>) -> Response {
    let value: Value = state.slot.snapshot().map_or(Value::Null, |j| json!(j));
    let mut response = Json(value).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn state() -> Arc<AppState> {
        Arc::new(AppState::new(Config {
            token: "0123456789abcdef-token".into(),
            install_dir: "/nonexistent".into(),
            project: "t".into(),
            docker: "/nonexistent/docker".into(),
            release_base: "http://127.0.0.1:9".into(),
            self_service: "superhet-updater".into(),
        }))
    }

    async fn call(
        app: &Router,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::from(body.to_owned())).expect("request"))
            .await
            .expect("response");
        let status = res.status();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[test]
    fn only_plain_release_versions_pass() {
        for ok in ["0.1.0", "0.1.0-alpha.5", "10.20.30-rc.1"] {
            assert!(valid_version(ok), "{ok}");
        }
        for bad in [
            "",
            "latest",
            "v0.1.0",
            "0.1.0+dev",
            "0.1",
            "-rf",
            "0.1.0 --x",
            "../1.0.0",
            "1.0.0;ls",
            "0.1.0-$(id)",
        ] {
            assert!(!valid_version(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn every_v1_call_needs_the_token() {
        let app = router(state());
        let (code, _) = call(&app, "GET", "/healthz", None, "").await;
        assert_eq!(code, StatusCode::OK);
        for (method, path) in [
            ("GET", "/v1/status"),
            ("GET", "/v1/job"),
            ("POST", "/v1/update"),
        ] {
            let (code, _) = call(&app, method, path, None, "{}").await;
            assert_eq!(code, StatusCode::UNAUTHORIZED, "{path}");
            let (code, _) = call(&app, method, path, Some("wrong"), "{}").await;
            assert_eq!(code, StatusCode::UNAUTHORIZED, "{path}");
        }
        let (code, body) = call(&app, "GET", "/v1/job", Some("0123456789abcdef-token"), "").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body, Value::Null);
    }

    #[tokio::test]
    async fn update_rejects_anything_but_a_version() {
        let app = router(state());
        let token = Some("0123456789abcdef-token");
        for body in [
            "{}",
            "{\"version\":\"1.0.0\",\"cmd\":\"ls\"}",
            "{\"version\":\"1.0.0;ls\"}",
            "nope",
        ] {
            let (code, _) = call(&app, "POST", "/v1/update", token, body).await;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
        }
    }
}
