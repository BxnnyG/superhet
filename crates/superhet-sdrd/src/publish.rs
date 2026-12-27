//! Non-blocking bridge from the DSP thread to NATS core publishing.

use async_nats::{Client, connection::State};
use tokio::sync::mpsc::{self, error::TrySendError};

/// Frames buffered between the DSP thread and the publisher task.
const QUEUE_FRAMES: usize = 8;

/// Start a publisher task for `subject` and return a sink for the DSP thread.
///
/// The sink never blocks: while NATS is not connected, or when the queue is full (NATS
/// lagging), the frame is dropped and counted. Spectrum is live, lossy data and is published
/// on core NATS (no JetStream); nothing is buffered across an outage.
pub fn spawn_spectrum_publisher(
    client: Client,
    subject: String,
    stream: &'static str,
) -> impl FnMut(Vec<u8>) + Send + 'static {
    let status = client.clone();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(QUEUE_FRAMES);
    tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if let Err(e) = client.publish(subject.clone(), frame.into()).await {
                tracing::warn!(error = %e, "spectrum publish failed");
            }
        }
    });
    move |frame| {
        let reason = if status.connection_state() != State::Connected {
            "bus is disconnected"
        } else {
            match tx.try_send(frame) {
                Ok(()) => return,
                Err(TrySendError::Full(_)) => "bus is lagging",
                Err(TrySendError::Closed(_)) => return,
            }
        };
        let n = crate::metrics::global().frame_dropped(stream);
        if n == 1 || n.is_multiple_of(250) {
            tracing::warn!(total = n, reason, stream, "dropping spectrum frames");
        }
    }
}

/// Frames buffered between the VFO thread and the audio publisher task (about 0.6 s of one VFO
/// at 20 ms per frame, with headroom for a few VFOs).
const AUDIO_QUEUE_FRAMES: usize = 128;

/// Start a publisher task for the audio of `device` and return a sink for the VFO thread.
///
/// The sink takes `(vfo_id, encoded AudioFrame)` and publishes on `sh.v1.dev.<dev>.audio.<vfo>`.
/// Like the spectrum sink it never blocks and drops (and counts) frames while the bus is
/// disconnected or lagging; audio is live data on core NATS.
///
/// # Errors
/// Fails if `device` is not usable as a subject token.
pub fn spawn_audio_publisher(
    client: Client,
    device: &str,
) -> Result<impl FnMut(u32, Vec<u8>) + Send + 'static, superhet_bus::subjects::InvalidToken> {
    spawn_vfo_publisher(client, device, "audio", AUDIO_QUEUE_FRAMES)
}

/// Start a publisher task for the RDS state of the VFOs of `device`; the sink takes
/// `(vfo_id, JSON message)` and publishes on `sh.v1.dev.<dev>.rds.<vfo>`. Same drop behaviour as
/// the audio sink; the small queue is plenty for a handful of messages per second.
///
/// # Errors
/// Fails if `device` is not usable as a subject token.
pub fn spawn_rds_publisher(
    client: Client,
    device: &str,
) -> Result<impl FnMut(u32, Vec<u8>) + Send + 'static, superhet_bus::subjects::InvalidToken> {
    spawn_vfo_publisher(client, device, "rds", RDS_QUEUE_MESSAGES)
}

/// Messages buffered between the VFO thread and the RDS publisher task.
const RDS_QUEUE_MESSAGES: usize = 32;

/// Start a publisher task for the tone state (CTCSS, DTMF) of the VFOs of `device`; the sink takes
/// `(vfo_id, JSON message)` and publishes on `sh.v1.dev.<dev>.tones.<vfo>`. Same drop behaviour as
/// the RDS sink.
///
/// # Errors
/// Fails if `device` is not usable as a subject token.
pub fn spawn_tones_publisher(
    client: Client,
    device: &str,
) -> Result<impl FnMut(u32, Vec<u8>) + Send + 'static, superhet_bus::subjects::InvalidToken> {
    spawn_vfo_publisher(client, device, "tones", TONES_QUEUE_MESSAGES)
}

/// Messages buffered between the VFO thread and the tone publisher task.
const TONES_QUEUE_MESSAGES: usize = 32;

/// Shared implementation: `sh.v1.dev.<dev>.<kind>.<vfo>`.
fn spawn_vfo_publisher(
    client: Client,
    device: &str,
    kind: &'static str,
    queue: usize,
) -> Result<impl FnMut(u32, Vec<u8>) + Send + 'static, superhet_bus::subjects::InvalidToken> {
    // Validate the device token once; per-frame subjects only add a numeric token.
    superhet_bus::subjects::audio(device, "0")?;
    let device = device.to_owned();
    let status = client.clone();
    let (tx, mut rx) = mpsc::channel::<(u32, Vec<u8>)>(queue);
    tokio::spawn(async move {
        while let Some((vfo, frame)) = rx.recv().await {
            let subject = format!(
                "{}.dev.{device}.{kind}.{vfo}",
                superhet_bus::subjects::PREFIX
            );
            if let Err(e) = client.publish(subject, frame.into()).await {
                tracing::warn!(error = %e, kind, "publish failed");
            }
        }
    });
    Ok(move |vfo, frame| {
        let reason = if status.connection_state() != State::Connected {
            "bus is disconnected"
        } else {
            match tx.try_send((vfo, frame)) {
                Ok(()) => return,
                Err(TrySendError::Full(_)) => "bus is lagging",
                Err(TrySendError::Closed(_)) => return,
            }
        };
        let n = crate::metrics::global().frame_dropped(kind);
        if n == 1 || n.is_multiple_of(250) {
            tracing::warn!(total = n, reason, kind, "dropping frames");
        }
    })
}

/// Chunks buffered between the VFO thread and the tap publisher task (about 1.3 s of a 250 kS/s
/// cu8 tap, 5 s of audio).
const TAP_QUEUE_CHUNKS: usize = 256;

/// Start a publisher task for the plugin input taps of `device`; the sink takes
/// `(tap id, bytes)` and publishes on `sh.v1.dev.<dev>.tap.<id>`. Same drop behaviour as the other
/// sinks (counted as stream `tap`): a plugin that cannot keep up loses samples instead of
/// stalling the VFO thread.
///
/// # Errors
/// Fails if `device` is not usable as a subject token.
pub fn spawn_tap_publisher(
    client: Client,
    device: &str,
) -> Result<crate::tap::TapSink, superhet_bus::subjects::InvalidToken> {
    superhet_bus::subjects::tap(device, "x")?;
    let device = device.to_owned();
    let status = client.clone();
    let (tx, mut rx) = mpsc::channel::<(String, Option<u64>, Vec<u8>)>(TAP_QUEUE_CHUNKS);
    tokio::spawn(async move {
        while let Some((id, tuned_hz, bytes)) = rx.recv().await {
            let subject = format!("{}.dev.{device}.tap.{id}", superhet_bus::subjects::PREFIX);
            let sent = match tuned_hz {
                Some(hz) => {
                    let mut headers = async_nats::HeaderMap::new();
                    headers.insert(superhet_bus::tap::TUNED_HEADER, hz.to_string());
                    client
                        .publish_with_headers(subject, headers, bytes.into())
                        .await
                }
                None => client.publish(subject, bytes.into()).await,
            };
            if let Err(e) = sent {
                tracing::warn!(error = %e, "tap publish failed");
            }
        }
    });
    Ok(Box::new(
        move |id: &str, tuned_hz: Option<u64>, bytes: Vec<u8>| {
            let reason = if status.connection_state() != State::Connected {
                "bus is disconnected"
            } else {
                match tx.try_send((id.to_owned(), tuned_hz, bytes)) {
                    Ok(()) => return,
                    Err(TrySendError::Full(_)) => "bus is lagging",
                    Err(TrySendError::Closed(_)) => return,
                }
            };
            let n = crate::metrics::global().frame_dropped("tap");
            if n == 1 || n.is_multiple_of(250) {
                tracing::warn!(total = n, reason, "dropping plugin input chunks");
            }
        },
    ))
}

/// Hits buffered between the scanner thread and the publisher task.
const SCAN_HIT_QUEUE: usize = 32;

/// Start a publisher task for the scanner hits of `device` (`sh.v1.dev.<dev>.scanner.hit`). The
/// sink never blocks; hits are dropped while the bus is away.
///
/// # Errors
/// Fails if `device` is not usable as a subject token.
pub fn spawn_scan_hit_publisher(
    client: Client,
    device: &str,
) -> Result<crate::scanner::HitSink, superhet_bus::subjects::InvalidToken> {
    let subject = superhet_bus::subjects::scanner_hit(device)?;
    let status = client.clone();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(SCAN_HIT_QUEUE);
    tokio::spawn(async move {
        while let Some(hit) = rx.recv().await {
            if let Err(e) = client.publish(subject.clone(), hit.into()).await {
                tracing::warn!(error = %e, "scanner hit publish failed");
            }
        }
    });
    Ok(Box::new(move |hit| {
        if status.connection_state() == State::Connected {
            let _ = tx.try_send(hit);
        }
    }))
}

/// Start a publisher task for the band survey reports of `device`
/// (`sh.v1.dev.<dev>.survey.report`). The sink never blocks; reports are dropped while the bus
/// is away (the next observation of the hop replaces them).
///
/// # Errors
/// Fails if `device` is not usable as a subject token.
pub fn spawn_survey_publisher(
    client: Client,
    device: &str,
) -> Result<crate::survey::ReportSink, superhet_bus::subjects::InvalidToken> {
    let subject = superhet_bus::subjects::survey_report(device)?;
    let status = client.clone();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(SCAN_HIT_QUEUE);
    tokio::spawn(async move {
        while let Some(report) = rx.recv().await {
            if let Err(e) = client.publish(subject.clone(), report.into()).await {
                tracing::warn!(error = %e, "survey report publish failed");
            }
        }
    });
    Ok(Box::new(move |report| {
        if status.connection_state() == State::Connected {
            let _ = tx.try_send(report);
        }
    }))
}
