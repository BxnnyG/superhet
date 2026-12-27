//! Superhet API service (HTTP edge). Port 8073 by default.

mod access;
mod admin;
mod adsb;
mod aircraft_auto;
mod aircraft_db;
mod ais;
mod audio_hub;
mod audio_ws;
mod audit;
mod auth;
mod bookmarks;
mod channel_plans;
mod clientinfo;
mod decoder_events;
mod device_access;
mod device_list;
mod devices;
mod disk;
mod hub;
mod maintenance;
mod map;
mod metrics;
mod online;
mod origin;
mod plugin_ui;
mod plugins;
mod profiles;
mod recorder;
mod recordings;
mod registry;
mod scanner;
mod settings;
mod share;
mod state_ws;
mod tiles;
mod updates;
mod view;
mod weather;
mod web;
mod ws;

use std::future::{Future, IntoFuture};
use std::net::SocketAddr;
use std::sync::Arc;

use axum::{Router, extract::State, http::StatusCode, middleware, routing::get};
use tracing_subscriber::EnvFilter;

/// Default listen address; override with `SUPERHET_LISTEN`.
/// How long `/readyz` waits for the database.
const PING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// How long open connections get to finish after a stop request.
const DRAIN: std::time::Duration = std::time::Duration::from_secs(5);

const DEFAULT_LISTEN: &str = "0.0.0.0:8073";

/// Optional backends probed by `/readyz`. Unconfigured backends are skipped.
#[derive(Clone, Default)]
struct Deps {
    db: Option<superhet_db::PgPool>,
    nats: Option<async_nats::Client>,
}

/// Everything below `/api/v1` except `/api/v1/auth/*` requires a valid session (and so do
/// unknown API paths); routes added to `protected` are covered automatically. The health probes
/// and the static web UI (all other GET/HEAD paths) are public.
fn app(
    web: web::Web,
    deps: Deps,
    auth: auth::AuthState,
    ws: ws::WsState,
    audio: audio_ws::AudioState,
    devices: devices::DevicesState,
    recorder: Arc<recorder::Manager>,
) -> Router {
    let share = share::ShareState::new(devices.clone(), ws.hub(), audio.hub());
    // Public by design (opaque-origin frames cannot send the session cookie, the files are plugin
    // code): the sandboxed panel assets, `plugin_ui` explains.
    let panel_assets = plugin_ui::router(devices.clone());
    let adsb_state = adsb::AdsbState::new(devices.clone(), deps.db.clone());
    aircraft_auto::spawn(adsb_state.clone(), deps.db.clone());
    let updates = updates::Updates::from_env(deps.db.clone());
    updates::spawn(updates.clone());
    let protected = Router::new()
        .merge(ws::router(ws))
        .merge(audio_ws::router(audio))
        .merge(state_ws::router(state_ws::StateWsState::new(
            devices.clone(),
        )))
        .merge(bookmarks::router(bookmarks::BookmarksState::new(
            devices.clone(),
            deps.db.clone(),
        )))
        .merge(channel_plans::router(
            channel_plans::ChannelPlansState::new(devices.clone(), deps.db.clone()),
        ))
        .merge(decoder_events::router(decoder_events::EventsState::new(
            devices.clone(),
            deps.db.clone(),
        )))
        .merge(profiles::router(profiles::ProfilesState::new(
            devices.clone(),
            deps.db.clone(),
        )))
        .merge(admin::router(admin::AdminState::new(
            auth.clone(),
            devices.clone(),
            updates,
        )))
        .merge(plugins::router(devices.clone()))
        .merge(map::router())
        .merge(online::router(online::OnlineState::new(devices.clone())))
        .merge(adsb::router(adsb_state))
        .merge(ais::router(ais::AisState::new(
            devices.clone(),
            deps.db.clone(),
        )))
        .merge(device_list::router(devices.clone()))
        .merge(scanner::router(devices.clone(), recorder.clone()))
        .merge(recordings::router(recordings::RecordingsState::new(
            devices.clone(),
            recorder,
        )))
        .merge(weather::router(weather::WeatherState::new(
            devices.clone(),
            deps.db.clone(),
        )))
        .merge(devices::router(devices));
    let router = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .with_state(deps)
        .route("/api/v1/version", get(version))
        .merge(panel_assets)
        .merge(share::router(share))
        .merge(auth::router(auth.clone()))
        .merge(auth::protect(protected, auth.clone()))
        .layer(middleware::from_fn_with_state(web, web::layer));
    // Outermost: banned addresses are turned away before login, guest entry and WS upgrades.
    auth::ban_gate(router, auth)
}

/// Public on purpose (the UI polls it while the api restarts after an update): the version and
/// nothing else. Revision, build date and release status are admin-only (`/api/v1/admin/updates`).
async fn version() -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        axum::Json(serde_json::json!({"version": superhet_buildinfo::current().version})),
    )
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz(State(deps): State<Deps>) -> (StatusCode, String) {
    let mut failures = Vec::new();
    if let Some(db) = &deps.db {
        // The web UI and the health check ask with short timeouts of their own.
        match tokio::time::timeout(PING_TIMEOUT, superhet_db::ping(db)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(%err, "readyz: database not ready");
                failures.push("database");
            }
            Err(_) => {
                tracing::warn!("readyz: database does not answer");
                failures.push("database");
            }
        }
    }
    if let Some(nats) = &deps.nats
        && nats.connection_state() != async_nats::connection::State::Connected
    {
        tracing::warn!("readyz: nats not connected");
        failures.push("nats");
    }
    if failures.is_empty() {
        (StatusCode::OK, "ok".to_owned())
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("not ready: {}", failures.join(", ")),
        )
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // Installed first, so a stop during start-up is not ignored.
    let stop = superhet_shutdown::signal_received();
    let (stopping_tx, stopping) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        stop.await;
        let _ = stopping_tx.send(true);
    });

    let db = superhet_db::connect_from_env().await?;
    if let Some(pool) = &db {
        superhet_db::migrate(pool).await?;
        tracing::info!("database ready, migrations applied");
    }
    // Connects in the background: the API starts without the bus and /readyz reports it.
    let nats = superhet_bus::connect_background_from_env("superhet-api").await?;
    if nats.is_some() {
        tracing::info!("nats client started (connecting in the background)");
    }
    map::init_from_env();
    let origins = origin::OriginPolicy::from_env();
    let auth = auth::AuthState::new(db.clone(), origins.clone(), auth::AuthConfig::from_env()?)?;
    auth.prepare_setup().await?;
    let banned = auth.reload_bans().await?;
    if banned > 0 {
        tracing::info!(banned, "address bans loaded");
    }
    auth.spawn_maintenance();
    // Reading the policy once lets the page's CSP allow the public-address lookup service when
    // the admin asks clients for it (docs/client-addresses.md).
    let _ = auth.settings().client_report().await;
    // Likewise for the photo service's image hosts (online aircraft details, ADR-0033).
    let _ = auth.settings().adsb_online().await;
    let ws = ws::WsState::new(
        Arc::new(hub::Hub::new(nats.clone())),
        origins.clone(),
        auth.clone(),
    );
    let devices = devices::DevicesState::new(nats.clone(), origins.clone(), auth.clone());
    let audio = audio_ws::AudioState::new(
        Arc::new(audio_hub::AudioHub::new(nats.clone())),
        origins,
        devices.clone(),
    );

    let recorder = recorder::Manager::new(
        recorder::Config::from_env(),
        nats.clone(),
        db.clone(),
        auth.audit().clone(),
    );
    tokio::spawn(Arc::clone(&recorder).run());

    let listen = std::env::var("SUPERHET_LISTEN").unwrap_or_else(|_| DEFAULT_LISTEN.to_owned());
    let addr: SocketAddr = listen.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    {
        let build = superhet_buildinfo::current();
        tracing::info!(
            version = build.version,
            revision = build.short_sha(),
            built = build.build_date,
            "superhet-api starting"
        );
    }
    tracing::info!(%addr, "superhet-api listening");
    if let Some(metrics_addr) =
        metrics::listen_addr(std::env::var(metrics::ENV_LISTEN).ok().as_deref())?
    {
        // Separate, unauthenticated, internal-only listener; never on the public port.
        let metrics_listener = tokio::net::TcpListener::bind(metrics_addr).await?;
        tracing::info!(addr = %metrics_addr, "metrics listening (internal, unauthenticated)");
        tokio::spawn(async move {
            if let Err(err) = axum::serve(metrics_listener, metrics::router()).await {
                tracing::error!(%err, "metrics listener stopped");
            }
        });
    }
    let web = web::Web::from_env().with_shares(Arc::clone(auth.share_links()));
    maintenance::spawn(auth.clone(), devices.clone());
    admin::survey::spawn_presence(devices.clone());
    // Trims the weather gallery to its quota and refreshes element sets the admin allowed.
    weather::WeatherState::new(devices.clone(), db.clone()).spawn_background();
    share::spawn_upkeep(auth.clone(), devices.clone());
    let app = app(
        web,
        Deps { db, nats },
        auth,
        ws,
        audio,
        devices,
        Arc::clone(&recorder),
    );
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stop_requested(stopping.clone()))
    .into_future();
    serve_until_stopped(server, stop_requested(stopping), recorder.stop_all(), DRAIN).await?;
    Ok(())
}

/// Run `server` until it ends. `close` (the running recordings) always runs: as soon as `stop`
/// is requested, while connections get `drain` to finish so that a slow client does not use up
/// the grace period of the files, or after a server that ended on its own, whose error is
/// returned so that the process exits.
async fn serve_until_stopped(
    server: impl Future<Output = std::io::Result<()>>,
    stop: impl Future<Output = ()>,
    close: impl Future<Output = ()>,
    drain: std::time::Duration,
) -> std::io::Result<()> {
    let mut server = std::pin::pin!(server);
    tokio::select! {
        served = &mut server => {
            close.await;
            served
        }
        () = stop => {
            let ((), served) = tokio::join!(close, tokio::time::timeout(drain, server));
            served.unwrap_or_else(|_| {
                tracing::warn!("connections still open; closing them");
                Ok(())
            })
        }
    }
}

/// Resolves once `stopping` turns true.
async fn stop_requested(mut stopping: tokio::sync::watch::Receiver<bool>) {
    // The sender only goes away after it has sent.
    let _ = stopping.wait_for(|stop| *stop).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use std::path::Path;
    use tower::ServiceExt;

    async fn get_path(path: &str) -> (StatusCode, Vec<u8>) {
        let auth = auth::AuthState::for_tests();
        let ws = ws::WsState::new(
            Arc::new(hub::Hub::new(None)),
            origin::OriginPolicy::default(),
            auth.clone(),
        );
        let devices = devices::DevicesState::for_tests();
        let audio = audio_ws::AudioState::new(
            Arc::new(audio_hub::AudioHub::new(None)),
            origin::OriginPolicy::default(),
            devices.clone(),
        );
        let response = app(
            web::Web::new(Path::new("/nonexistent")),
            Deps::default(),
            auth,
            ws,
            audio,
            devices,
            recorder::Manager::for_tests(std::env::temp_dir().join("superhet-api-test")),
        )
        .oneshot(
            Request::builder()
                .uri(path)
                .body(Body::empty())
                .expect("valid request"),
        )
        .await
        .expect("infallible");
        let status = response.status();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (status, body.to_vec())
    }

    #[tokio::test]
    async fn a_server_error_ends_the_process_after_closing_the_recordings() {
        let closed = std::sync::atomic::AtomicBool::new(false);
        let served = serve_until_stopped(
            async { Err(std::io::Error::other("accept failed")) },
            std::future::pending(),
            async { closed.store(true, std::sync::atomic::Ordering::SeqCst) },
            DRAIN,
        )
        .await;
        assert!(served.is_err());
        assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_stop_closes_the_recordings_and_gives_up_on_open_connections() {
        let closed = std::sync::atomic::AtomicBool::new(false);
        let served = serve_until_stopped(
            std::future::pending(),
            async {},
            async { closed.store(true, std::sync::atomic::Ordering::SeqCst) },
            std::time::Duration::from_millis(20),
        )
        .await;
        assert!(served.is_ok());
        assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn healthz_returns_ok() {
        let (status, body) = get_path("/healthz").await;
        assert!(status.is_success());
        assert_eq!(&body[..], b"ok");
    }

    #[tokio::test]
    async fn readyz_is_ok_without_configured_backends() {
        let (status, body) = get_path("/readyz").await;
        assert!(status.is_success());
        assert_eq!(&body[..], b"ok");
    }

    #[tokio::test]
    async fn protected_routes_and_unknown_paths_answer_401_without_a_session() {
        for path in [
            "/api/v1/devices/rtl0/state",
            "/api/v1/ws/spectrum?dev=rtl0",
            "/api/v1/ws/audio?dev=rtl0",
            "/api/v1/ws/state?dev=rtl0",
            "/api/v1/profiles",
            "/api/v1/recordings",
            "/api/v1/recordings/config",
            "/api/v1/recordings/1/file",
            "/api/v1/weather/config",
            "/api/v1/weather/captures",
            "/api/v1/weather/captures/1700000000-0001/images/a.png",
            "/api/v1/devices/rtl0/vfos/1/replay",
            "/api/v1/bookmarks",
            "/api/v1/decoder-events",
            "/api/v1/decoder-events/export.csv",
            "/api/v1/ws/events?dev=rtl0",
            "/api/v1/devices/rtl0/lock",
            "/api/v1/does/not/exist",
        ] {
            let (status, body) = get_path(path).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(&body[..], br#"{"error":"unauthenticated"}"#, "{path}");
        }
    }

    #[tokio::test]
    async fn panel_assets_are_public_but_the_panel_list_is_not() {
        // The sandboxed frame has no session cookie: its files answer without one (here: the
        // plugin host is missing), while the list of panels needs a session.
        let (status, _) = get_path("/api/v1/plugin-ui/org.superhet.example.echo/index.html").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let (status, _) = get_path("/api/v1/plugin-panels").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn missing_web_dir_answers_a_plain_404_hint_for_ui_paths() {
        for path in ["/", "/some/route"] {
            let (status, body) = get_path(path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert!(String::from_utf8_lossy(&body).contains("SUPERHET_WEB_DIR"));
        }
    }

    #[tokio::test]
    async fn auth_endpoints_are_public_but_need_a_database() {
        let (status, body) = get_path("/api/v1/auth/status").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(&body[..], br#"{"error":"unavailable"}"#);
    }
}
