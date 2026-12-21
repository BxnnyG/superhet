//! `superhet-updater`: the optional helper that applies updates (ADR-0037, `docs/updates.md`).
//!
//! It runs as its own container behind the compose profile `updater`, with the Docker socket and
//! the install directory mounted. **Access to the Docker socket is root on the host.** To keep
//! that exposure small the service
//!
//! - listens on the internal `backend` network only (never a published port) and answers only
//!   requests that carry the shared secret (`SUPERHET_UPDATER_TOKEN`) as a bearer token,
//! - does exactly one thing: bring the compose project to a given released version (download and
//!   verify the release's `compose.yaml`, `docker compose pull`, pin `SUPERHET_TAG`,
//!   `docker compose up -d`), and refuses everything else,
//! - accepts a version number, never a command, image name or URL, and starts `docker` with a
//!   fixed argument list.
//!
//! Progress is kept in memory (the last job with its output lines) and read through `/v1/job`.

mod env_file;
mod job;
mod policy;
mod server;
mod worker;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use tracing_subscriber::EnvFilter;

/// Default listen address; override with `SUPERHET_UPDATER_LISTEN`.
const DEFAULT_LISTEN: &str = "0.0.0.0:8077";
/// Shortest accepted shared secret.
const MIN_TOKEN_LEN: usize = 16;

/// Settings from the environment.
#[derive(Debug, Clone)]
pub struct Config {
    /// Shared secret the api sends as `Authorization: Bearer`.
    pub token: String,
    /// Directory with `compose.yaml` and `.env` (mounted at the same path as on the host, so the
    /// bind mounts of the compose file resolve for the host's Docker daemon).
    pub install_dir: PathBuf,
    /// Compose project name.
    pub project: String,
    /// The `docker` binary.
    pub docker: String,
    /// Release asset base, `<base>/v<version>/compose.yaml`.
    pub release_base: String,
    /// This service's own name in the compose file: never recreated by an update (it would kill
    /// itself in the middle of the job), it picks up the new image on the next manual `up`.
    pub self_service: String,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let get = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let token = get("SUPERHET_UPDATER_TOKEN").ok_or(
            "SUPERHET_UPDATER_TOKEN is not set; run scripts/gen-secrets.sh or add a random value to .env",
        )?;
        if token.len() < MIN_TOKEN_LEN {
            return Err(format!(
                "SUPERHET_UPDATER_TOKEN must have at least {MIN_TOKEN_LEN} characters"
            ));
        }
        Ok(Self {
            token,
            install_dir: get("SUPERHET_INSTALL_DIR")
                .map_or_else(|| PathBuf::from("/opt/superhet"), PathBuf::from),
            project: get("SUPERHET_UPDATER_PROJECT").unwrap_or_else(|| "superhet".to_owned()),
            docker: get("SUPERHET_UPDATER_DOCKER").unwrap_or_else(|| "docker".to_owned()),
            release_base: get("SUPERHET_UPDATER_RELEASE_BASE")
                .unwrap_or_else(|| {
                    "https://github.com/BxnnyG/superhet/releases/download".to_owned()
                })
                .trim_end_matches('/')
                .to_owned(),
            self_service: get("SUPERHET_UPDATER_SERVICE")
                .unwrap_or_else(|| "superhet-updater".to_owned()),
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let config = Config::from_env()?;
    let listen =
        std::env::var("SUPERHET_UPDATER_LISTEN").unwrap_or_else(|_| DEFAULT_LISTEN.to_owned());
    let addr: SocketAddr = listen.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let build = superhet_buildinfo::current();
    tracing::info!(
        version = build.version,
        install_dir = %config.install_dir.display(),
        project = %config.project,
        %addr,
        "superhet-updater listening"
    );
    let app = server::router(Arc::new(server::AppState::new(config)));
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}
