//! Waiting for the request to stop. `docker stop` sends SIGTERM, and a process that runs as
//! PID 1 of its container ignores it unless it installs a handler.

use std::future::Future;

#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};

#[cfg(unix)]
fn listen(kind: SignalKind) -> Option<Signal> {
    signal(kind)
        .inspect_err(|err| tracing::warn!(%err, "cannot install a signal handler"))
        .ok()
}

#[cfg(unix)]
async fn received(signal: Option<Signal>) {
    match signal {
        Some(mut signal) => {
            signal.recv().await;
        }
        None => std::future::pending().await,
    }
}

/// Resolves on SIGTERM or SIGINT (ctrl-c). The handlers are installed by the call itself, not
/// by the first poll, so a signal that arrives during start-up is not lost.
///
/// # Panics
/// Outside a Tokio runtime.
#[cfg(unix)]
pub fn signal_received() -> impl Future<Output = ()> + Send + 'static {
    let term = listen(SignalKind::terminate());
    let int = listen(SignalKind::interrupt());
    async move {
        tokio::select! {
            () = received(term) => {}
            () = received(int) => {}
        }
        tracing::info!("shutting down");
    }
}

/// Resolves on ctrl-c.
#[cfg(not(unix))]
pub fn signal_received() -> impl Future<Output = ()> + Send + 'static {
    async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
        tracing::info!("shutting down");
    }
}
