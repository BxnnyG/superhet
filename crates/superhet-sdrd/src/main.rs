//! Superhet SDR daemon (device and DSP, one instance per SDR). Port 8074 by default.
//!
//! With `SUPERHET_DEVICE` set (e.g. `file:/data/capture.cu8?format=cu8&rate=2048000&freq=100000000`)
//! and NATS configured, spectrum frames are published on `sh.v1.dev.<id>.spectrum`, control
//! requests are served on `sh.v1.dev.<id>.ctl.*` (including VFOs, whose Opus audio goes to
//! `sh.v1.dev.<id>.audio.<vfo>`) and the device state is kept in the KV bucket
//! `STATE` (see `docs/api-devices.md`). While the gateway leases a slice (`ctl.spectrum.zoom`), a
//! zoom spectrum with real resolution is published on `sh.v1.dev.<id>.spectrum.zoom`.

mod audio;
mod config;
mod control;
mod controller;
mod iqring;
mod lock;
mod metrics;
mod overload;
mod pipeline;
mod publish;
mod rds_detail;
mod rds_quality;
mod scanner;
mod service;
mod source;
mod survey;
mod tap;
mod vfo;
mod window;
mod zoom;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::{
    Router,
    extract::State,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use tracing_subscriber::EnvFilter;

/// Default listen address; override with `SUPERHET_LISTEN`.
const DEFAULT_LISTEN: &str = "0.0.0.0:8074";

/// What `/readyz` looks at.
#[derive(Clone, Default)]
struct Deps {
    /// A device is configured, so the stream and the bus must both be up.
    device_expected: bool,
    /// True while samples arrive from the device.
    pipeline_running: Option<Arc<AtomicBool>>,
    /// False once the DSP thread, which also reopens a lost source, has died.
    pipeline_alive: Option<Arc<AtomicBool>>,
    /// Bus client (connecting in the background).
    nats: Option<async_nats::Client>,
    /// What `/metrics` reads besides the process counters.
    metrics: Option<MetricsSource>,
}

/// Live objects `/metrics` renders the gauges from.
#[derive(Clone)]
struct MetricsSource {
    device: String,
    control: Arc<dyn superhet_device::DeviceControl>,
    vfos: Arc<vfo::VfoShared>,
    overload: Arc<overload::OverloadStatus>,
}

fn app(deps: Deps) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics_text))
        .with_state(deps)
}

/// Prometheus text exposition; counters only, see `docs/perf.md`. This port is internal (not
/// published by the compose files) and carries no authentication.
async fn metrics_text(State(deps): State<Deps>) -> impl IntoResponse {
    let body = match &deps.metrics {
        Some(src) => {
            let state = src.control.state();
            let tuning = vfo::Tuning {
                center_hz: state.center_hz,
                sample_rate: state.sample_rate,
            };
            let (_, vfos) = src.vfos.snapshot();
            let mut text =
                metrics::global().render(&src.device, Some(tuning), &vfos, &src.overload);
            text.push_str(&metrics::render_signal(
                &src.device,
                src.control.outage().as_ref(),
            ));
            text
        }
        None => metrics::global().render("", None, &[], &overload::OverloadStatus::default()),
    };
    (
        [(header::CONTENT_TYPE, superhet_bus::metrics::CONTENT_TYPE)],
        body,
    )
}

/// Liveness. A missing signal is not a failure here: restarting the container would not plug
/// the stick back in, the daemon reopens the source itself (see `/readyz` and ADR-0042).
async fn healthz(State(deps): State<Deps>) -> (StatusCode, &'static str) {
    if deps
        .pipeline_alive
        .as_ref()
        .is_some_and(|a| !a.load(Ordering::Acquire))
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "dsp thread stopped");
    }
    (StatusCode::OK, "ok")
}

/// 200 `ok` when ready (also without a configured device: health-only mode); otherwise 503
/// with a small JSON body naming the first missing prerequisite.
async fn readyz(State(deps): State<Deps>) -> impl IntoResponse {
    if !deps.device_expected {
        return (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain")], "ok");
    }
    let reason = if !deps
        .pipeline_running
        .as_ref()
        .is_some_and(|r| r.load(Ordering::Acquire))
    {
        Some(r#"{"ready":false,"reason":"device stream not running"}"#)
    } else if !deps
        .nats
        .as_ref()
        .is_some_and(|c| c.connection_state() == async_nats::connection::State::Connected)
    {
        Some(r#"{"ready":false,"reason":"nats not connected"}"#)
    } else {
        None
    };
    match reason {
        None => (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain")], "ok"),
        Some(body) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "application/json")],
            body,
        ),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // Installed first: start-up may wait for the bus, and `docker stop` must work then too.
    let mut stop = Box::pin(superhet_shutdown::signal_received());
    let config = config::Config::from_env()?;
    // Keep the running parts alive for the lifetime of the process.
    let (_running, control_service, deps) = tokio::select! {
        started = start_pipeline(&config) => started?,
        () = &mut stop => return Ok(()),
    };

    let listen = std::env::var("SUPERHET_LISTEN").unwrap_or_else(|_| DEFAULT_LISTEN.to_owned());
    let addr: SocketAddr = listen.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "superhet-sdrd listening");
    axum::serve(listener, app(deps))
        .with_graceful_shutdown(stop)
        .await?;
    if let Some(service) = control_service {
        service.shutdown().await;
    }
    Ok(())
}

/// The device pipeline and the VFO audio thread; dropped in field order (device first).
struct Running {
    _pipeline: pipeline::Pipeline,
    _audio: audio::AudioEngine,
    _iq_ring: Option<iqring::IqRecorder>,
}

/// Open the device and start the pipelines. NATS connects in the background, so a missing or
/// restarting server never prevents start-up; frames are dropped until it is reachable.
async fn start_pipeline(
    config: &config::Config,
) -> Result<(Option<Running>, Option<service::Service>, Deps), Box<dyn std::error::Error>> {
    let Some(spec) = &config.device_spec else {
        tracing::warn!("SUPERHET_DEVICE not set; running health-only");
        return Ok((None, None, Deps::default()));
    };
    let mut deps = Deps {
        device_expected: true,
        ..Deps::default()
    };
    let Some(client) = superhet_bus::connect_background_from_env("superhet-sdrd").await? else {
        tracing::warn!("SUPERHET_NATS_URL not set; spectrum pipeline disabled");
        return Ok((None, None, deps));
    };
    deps.nats = Some(client.clone());
    let subject = superhet_bus::subjects::spectrum(&config.device_id)?;
    let source = source::Source::from_spec(spec)?;
    let initial = superhet_device::DeviceControl::state(source.control.as_ref());
    tracing::info!(device = initial.driver, %subject, "starting spectrum pipeline");
    let vfos = Arc::new(vfo::VfoShared::with_max(config.max_vfos));
    let audio_sink = publish::spawn_audio_publisher(client.clone(), &config.device_id)?;
    let rds_sink = publish::spawn_rds_publisher(client.clone(), &config.device_id)?;
    let tones_sink = publish::spawn_tones_publisher(client.clone(), &config.device_id)?;
    let taps = Arc::new(tap::TapShared::default());
    let tap_output = tap::TapOutput {
        shared: Arc::clone(&taps),
        sink: publish::spawn_tap_publisher(client.clone(), &config.device_id)?,
    };
    let audio = audio::AudioEngine::start_with_taps(
        Arc::clone(&vfos),
        audio_sink,
        rds_sink,
        tones_sink,
        Some(tap_output),
    )?;
    let spectrum_sink = publish::spawn_spectrum_publisher(client.clone(), subject, "spectrum");
    // The scanner measures the same frames the browsers get; capture is off unless it runs.
    let scan_probe = Arc::new(scanner::ScanProbe::default());
    let sink = {
        let probe = Arc::clone(&scan_probe);
        let mut publish = spectrum_sink;
        move |frame: Vec<u8>| {
            probe.offer(&frame);
            publish(frame);
        }
    };
    let zoom_handle = zoom::ZoomHandle::default();
    let zoom_sink = publish::spawn_spectrum_publisher(
        client.clone(),
        superhet_bus::subjects::spectrum_zoom(&config.device_id)?,
        "zoom",
    );
    let zoom_engine =
        zoom::ZoomEngine::new(zoom_handle.clone(), config.spectrum.clone(), zoom_sink);
    // Optional wideband IQ ring (off by default): its own thread, fed from the DSP thread.
    let mut iq_tap = audio.tap();
    let mut iq_ring = None;
    let mut ring_handle = None;
    if config.iq_ring.enabled() {
        let ring = iqring::IqRing::new(config.iq_ring, initial.sample_rate);
        let (recorder, feed) = iqring::IqRecorder::start(Arc::clone(&ring))?;
        tracing::info!(
            seconds = config.iq_ring.seconds,
            capacity_mb = ring.status().capacity_bytes / (1024 * 1024),
            "IQ ring enabled"
        );
        iq_tap = iq_tap.with_ring(feed);
        iq_ring = Some(recorder);
        ring_handle = Some(ring);
    }
    let pipeline = pipeline::Pipeline::start(
        source,
        &config.spectrum,
        sink,
        Some(iq_tap),
        Some(zoom_engine),
    )?;
    deps.pipeline_running = Some(pipeline.running_flag());
    deps.pipeline_alive = Some(pipeline.alive_flag());
    deps.metrics = Some(MetricsSource {
        device: config.device_id.clone(),
        control: pipeline.control(),
        vfos: Arc::clone(&vfos),
        overload: pipeline.overload(),
    });
    let service = service::start(
        client,
        service::Identity {
            id: config.device_id.clone(),
            label: config.label.clone(),
        },
        pipeline.control(),
        vfos,
        zoom_handle,
        pipeline.overload(),
        taps,
        scan_probe,
        ring_handle,
    )
    .await?;
    let running = Running {
        _pipeline: pipeline,
        _audio: audio,
        _iq_ring: iq_ring,
    };
    Ok((Some(running), Some(service), deps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn get_path(deps: Deps, path: &str) -> (StatusCode, Vec<u8>) {
        let response = app(deps)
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
    async fn healthz_returns_ok() {
        let (status, body) = get_path(Deps::default(), "/healthz").await;
        assert!(status.is_success());
        assert_eq!(&body[..], b"ok");
    }

    #[tokio::test]
    async fn metrics_are_served_as_prometheus_text() {
        let (status, body) = get_path(Deps::default(), "/metrics").await;
        assert!(status.is_success());
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("# TYPE superhet_sdrd_dropped_blocks_total counter"));
        assert!(text.contains("superhet_sdrd_dropped_blocks_total{stage=\"device\"} "));
    }

    #[tokio::test]
    async fn readyz_is_ok_without_device() {
        let (status, body) = get_path(Deps::default(), "/readyz").await;
        assert!(status.is_success());
        assert_eq!(&body[..], b"ok");
    }

    #[tokio::test]
    async fn readyz_is_unavailable_while_pipeline_is_down() {
        let deps = Deps {
            device_expected: true,
            pipeline_alive: None,
            pipeline_running: Some(Arc::new(AtomicBool::new(false))),
            nats: None,
            metrics: None,
        };
        let (status, body) = get_path(deps, "/readyz").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(String::from_utf8_lossy(&body).contains("device stream not running"));
    }

    #[tokio::test]
    async fn readyz_is_unavailable_while_nats_is_down() {
        // Port 1 is never listening; the client keeps retrying in the background.
        let config = superhet_bus::BusConfig {
            url: "nats://127.0.0.1:1".into(),
            auth: superhet_bus::Auth::None,
            client_name: "sdrd-test".into(),
        };
        let client = superhet_bus::connect_background(&config)
            .await
            .expect("background connect returns immediately");
        let deps = Deps {
            device_expected: true,
            pipeline_alive: None,
            pipeline_running: Some(Arc::new(AtomicBool::new(true))),
            nats: Some(client),
            metrics: None,
        };
        let (status, body) = get_path(deps, "/readyz").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(String::from_utf8_lossy(&body).contains("nats not connected"));
    }
}
