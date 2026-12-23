//! IQ instant replay: save the last seconds of the daemon's wideband IQ ring as a SigMF
//! recording (ADR-0028, `docs/recordings.md`).
//!
//! The ring lives in `superhet-sdrd` (`SUPERHET_IQ_RING_SECONDS`, off by default). This side asks
//! the daemon for a dump (`ctl.iqring.dump`) and pulls it chunk by chunk (`ctl.iqring.read`), so
//! only one chunk is ever in memory here however slow the disk is. The file is always one
//! unbroken stretch: the first missing or overwritten chunk ends it, and anything short of the
//! whole dump ends as `failed` with `meta.incomplete`.

use std::future::Future;

use superhet_bus::iqring as wire;
use tokio::io::AsyncWrite;

use super::*;

/// Time the daemon gets to answer a ring request.
const ASK: Duration = Duration::from_secs(3);

/// What a request to save the IQ ring needs.
#[derive(Debug, Clone)]
pub struct IqRingSave {
    /// Device id.
    pub device: String,
    /// Seconds to save (at most what the ring holds).
    pub seconds: u32,
    /// Display name; empty = derived from the centre frequency.
    pub title: String,
    /// Owner.
    pub owner: Owner,
    /// Device label for `core:hw`.
    pub hw: Option<String>,
}

/// What the daemon's ring holds, as reported by `ctl.iqring.status`.
#[derive(Debug, Clone, PartialEq)]
pub struct RingStatus {
    /// The ring runs at all.
    pub enabled: bool,
    /// Configured window in seconds.
    pub seconds: u64,
    /// Allocated memory in bytes.
    pub capacity_bytes: u64,
    /// Seconds a save would return right now.
    pub dumpable_seconds: f64,
    /// Sample rate of the buffered data.
    pub rate: u64,
    /// Centre frequency of the buffered data.
    pub center_hz: u64,
    /// A dump is running.
    pub dumping: bool,
}

impl RingStatus {
    fn parse(reply: &Value) -> Self {
        Self {
            enabled: reply["enabled"] == true,
            seconds: reply["seconds"].as_u64().unwrap_or(0),
            capacity_bytes: reply["capacity_bytes"].as_u64().unwrap_or(0),
            dumpable_seconds: reply["dumpable_seconds"].as_f64().unwrap_or(0.0),
            rate: reply["rate"].as_u64().unwrap_or(0),
            center_hz: reply["center_hz"].as_u64().unwrap_or(0),
            dumping: reply["dumping"] == true,
        }
    }

    /// JSON for the REST status route.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "enabled": self.enabled, "seconds": self.seconds, "datatype": "cu8",
            "capacity_bytes": self.capacity_bytes, "dumpable_seconds": self.dumpable_seconds,
            "rate": self.rate, "center_hz": self.center_hz, "dumping": self.dumping,
            "bytes_per_second": self.rate * 2,
        })
    }
}

impl Manager {
    async fn ask_daemon(&self, subject: String, body: Value) -> Result<Value, StartError> {
        let client = self.nats.clone().ok_or(StartError::NoBus)?;
        let payload = serde_json::to_vec(&body).map_err(internal)?;
        let reply = tokio::time::timeout(ASK, client.request(subject, payload.into()))
            .await
            .map_err(|_| StartError::Daemon("the device daemon did not answer".into()))?
            .map_err(|_| StartError::Daemon("the device daemon is not reachable".into()))?;
        let reply: Value = serde_json::from_slice(&reply.payload).unwrap_or(Value::Null);
        if reply["ok"] == true {
            Ok(reply)
        } else {
            let why = reply["error"]
                .as_str()
                .unwrap_or("request refused")
                .to_owned();
            Err(match reply["code"].as_str() {
                Some("not_found") => StartError::Empty,
                Some("conflict") => StartError::TooMany,
                _ => StartError::Daemon(why),
            })
        }
    }

    /// State of the IQ ring of `device`.
    ///
    /// # Errors
    /// [`StartError::NoBus`] or [`StartError::Daemon`] when the daemon cannot be asked.
    pub async fn iq_ring_status(&self, device: &str) -> Result<RingStatus, StartError> {
        let subject = ctl_subject(device, "status")?;
        let reply = self.ask_daemon(subject, json!({"v": 1})).await?;
        Ok(RingStatus::parse(&reply))
    }

    /// Save the last seconds of the IQ ring as a SigMF recording.
    ///
    /// # Errors
    /// [`StartError`]: the ring is off or empty, the quota is full, or storage fails.
    pub async fn save_iq_ring(self: &Arc<Self>, req: IqRingSave) -> Result<db::Record, StartError> {
        let pool = self.db.clone().ok_or(StartError::NoDatabase)?;
        let client = self.nats.clone().ok_or(StartError::NoBus)?;
        if lock(&self.active).len() >= MAX_ACTIVE {
            return Err(StartError::TooMany);
        }
        let status = self.iq_ring_status(&req.device).await?;
        if !status.enabled {
            return Err(StartError::Invalid(
                "the IQ ring is off (SUPERHET_IQ_RING_SECONDS on the device daemon)".into(),
            ));
        }
        if status.dumping {
            return Err(StartError::TooMany);
        }
        let seconds = f64::from(req.seconds).min(status.dumpable_seconds);
        if seconds < 0.05 {
            return Err(StartError::Empty);
        }
        // Room for what the daemon will send, with a little slack for the rate rounding.
        let estimate = (seconds * status.rate as f64 * 2.0) as u64 + 4096;
        if !self.ensure_space(estimate).await? {
            return Err(StartError::QuotaFull);
        }
        let id = db::reserve_id(&pool).await.map_err(internal)?;
        let tap_id = format!("ring{id}");
        let reply = self
            .ask_daemon(
                ctl_subject(&req.device, "dump")?,
                json!({"v": 1, "id": tap_id, "seconds": req.seconds}),
            )
            .await?;
        let (Some(bytes), Some(rate), Some(center_hz)) = (
            reply["bytes"].as_u64(),
            reply["rate"].as_u64().and_then(|r| u32::try_from(r).ok()),
            reply["center_hz"].as_u64(),
        ) else {
            return Err(StartError::Daemon("unexpected reply".into()));
        };
        let source = DaemonDump {
            client,
            read: ctl_subject(&req.device, "read")?,
            done: ctl_subject(&req.device, "done")?,
            id: tap_id,
        };
        let gaps = reply["gaps"].as_u64().unwrap_or(0);
        let wall_ms = reply["wall_ms"].as_u64().unwrap_or(0);
        let start_ms = reply["start_unix_ns"]
            .as_u64()
            .map_or_else(now_ms, |ns| i64::try_from(ns / 1_000_000).unwrap_or(0));
        let freq = i64::try_from(center_hz).ok();
        let stem = files::make_stem(id, freq);
        let data = files::resolve(&self.cfg.dir, Kind::Iq, &stem, Part::Main)
            .ok_or_else(|| StartError::Internal("bad stem".into()))?;
        let meta_path = files::resolve(&self.cfg.dir, Kind::Iq, &stem, Part::Meta)
            .ok_or_else(|| StartError::Internal("bad stem".into()))?;
        tokio::fs::create_dir_all(self.cfg.dir.join("iq"))
            .await
            .map_err(internal)?;
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&data)
            .await
            .map_err(internal)?;
        let title = if req.title.is_empty() {
            format!("IQ replay {}", mhz(freq.unwrap_or(0)))
        } else {
            req.title.clone()
        };
        let meta = Meta {
            datatype: Datatype::Cu8,
            sample_rate: rate,
            frequency_hz: center_hz as f64,
            start_unix_ms: start_ms,
            description: title.clone(),
            recorder: format!("Superhet {}", env!("CARGO_PKG_VERSION")),
            hw: req.hw.clone(),
            bandwidth_hz: None,
            label: Some("instant replay".into()),
        };
        let _ = tokio::fs::write(&meta_path, meta.to_json(None, None).to_string()).await;
        let new = db::New {
            id,
            kind: "iq".into(),
            source: "replay".into(),
            stem,
            title,
            device: req.device.clone(),
            vfo: None,
            freq_hz: freq,
            mode: None,
            owner_name: Some(req.owner.name.clone()),
            owner_id: Some(req.owner.id.clone()),
            started_ms: start_ms,
            state: "recording".into(),
            duration_ms: 0,
            size_bytes: 0,
            meta: json!({
                "datatype": "cu8", "sample_rate": rate, "source": "ring",
                "expected_bytes": bytes, "replay_seconds": req.seconds,
            }),
        };
        let cleanup = |data: PathBuf, meta: PathBuf| async move {
            let _ = tokio::fs::remove_file(data).await;
            let _ = tokio::fs::remove_file(meta).await;
        };
        if let Err(err) = db::insert(&pool, &new).await {
            cleanup(data, meta_path).await;
            return Err(internal(err));
        }
        let (stop_tx, stop_rx) = watch::channel(None);
        let (done_tx, done_rx) = oneshot::channel();
        let shared = Arc::new(Shared {
            bytes: AtomicU64::new(0),
            duration_ms: AtomicU64::new(0),
        });
        let registered = self.register(
            id,
            Active {
                stop: stop_tx,
                done: Some(done_rx),
                shared: Arc::clone(&shared),
            },
        );
        if let Err(err) = registered {
            let _ = db::delete(&pool, id).await;
            cleanup(data, meta_path).await;
            return Err(err);
        }
        let manager = Arc::clone(self);
        let job = RingJob {
            id,
            rate,
            center_hz,
            expected: bytes,
            wall_ms,
            gaps,
            meta,
            meta_path,
        };
        tokio::spawn(async move {
            manager.run_ring(job, file, source, stop_rx, shared).await;
            let _ = done_tx.send(());
        });
        db::get(&pool, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| StartError::Internal("row vanished".into()))
    }

    async fn run_ring(
        self: Arc<Self>,
        job: RingJob,
        mut file: tokio::fs::File,
        mut source: DaemonDump,
        stop: watch::Receiver<Option<Stop>>,
        shared: Arc<Shared>,
    ) {
        let RingJob {
            id,
            rate,
            center_hz,
            expected,
            wall_ms,
            gaps,
            mut meta,
            meta_path,
        } = job;
        let mut hash = DataHash::new();
        let interrupted = || {
            if stop.has_changed().unwrap_or(true) {
                Some(End::Stopped)
            } else if self.quota_exhausted() {
                Some(End::Quota)
            } else {
                None
            }
        };
        let progress = |written: u64| {
            shared.bytes.store(written, Ordering::Relaxed);
            let ms = written / 2 * 1000 / u64::from(rate.max(1));
            shared.duration_ms.store(ms, Ordering::Relaxed);
        };
        let (written, mut end) = pull_dump(
            &mut source,
            &mut file,
            &mut hash,
            expected,
            interrupted,
            progress,
        )
        .await;
        source.finish().await;
        // Disk full can surface only now.
        if let Err(err) = file.sync_data().await {
            tracing::warn!(%err, id, "IQ replay not on disk");
            end = End::Error;
        }
        drop(file);
        if end == End::Complete && gaps > 0 {
            end = End::Gap;
        }
        let samples = written / 2;
        let duration_ms = samples * 1000 / u64::from(rate.max(1));
        // Share of the wall time the ring covered that ended up in the file.
        let completeness = if wall_ms == 0 {
            100.0
        } else {
            ((duration_ms as f64 / wall_ms as f64) * 100.0)
                .clamp(0.0, 100.0)
                .round()
        };
        tracing::info!(
            id,
            written,
            expected,
            reason = end.as_str(),
            "IQ replay written"
        );
        let incomplete = end != End::Complete;
        if incomplete {
            meta.description = format!("{} (incomplete: {})", meta.description, end.as_str());
        }
        let digest = hash.finish_hex();
        let doc = meta.to_json(Some(samples), Some(&digest));
        let meta_failed = tokio::fs::write(&meta_path, doc.to_string()).await.is_err();
        let info = json!({
            "datatype": "cu8", "sample_rate": rate, "samples": samples, "sha512": digest,
            "end_reason": end.as_str(), "incomplete": incomplete, "gaps": gaps,
            "completeness_percent": completeness, "source": "ring",
            "center_hz": center_hz, "expected_bytes": expected,
        });
        self.finish(
            id,
            Kind::Iq,
            incomplete || meta_failed,
            samples == 0,
            duration_ms,
            info,
        )
        .await;
    }
}

/// How a dump ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Complete,
    /// Samples are missing inside or after what is in the file.
    Gap,
    /// The ring overwrote data before it was read (slow disk).
    Overrun,
    /// The daemon stopped answering or forgot the dump.
    StreamEnded,
    Stopped,
    Quota,
    /// Writing the file failed.
    Error,
}

impl End {
    fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Gap => "gap",
            Self::Overrun => "overrun",
            Self::StreamEnded => "stream_ended",
            Self::Stopped => "stopped",
            Self::Quota => "quota",
            Self::Error => "error",
        }
    }
}

/// Where the chunks of a dump come from.
trait ChunkSource {
    /// The reply for the chunk at `offset` (see [`wire`]), or how the dump ended.
    fn chunk(&mut self, offset: u64) -> impl Future<Output = Result<Vec<u8>, End>> + Send;
}

/// The daemon's dump, read by request / reply.
struct DaemonDump {
    client: Client,
    read: String,
    done: String,
    id: String,
}

impl ChunkSource for DaemonDump {
    async fn chunk(&mut self, offset: u64) -> Result<Vec<u8>, End> {
        let body = json!({"v": 1, "id": self.id, "offset": offset}).to_string();
        let request = self.client.request(self.read.clone(), body.into());
        let Ok(Ok(reply)) = tokio::time::timeout(ASK, request).await else {
            return Err(End::StreamEnded);
        };
        if wire::decode_chunk(&reply.payload).is_some() {
            return Ok(reply.payload.to_vec());
        }
        let error: Value = serde_json::from_slice(&reply.payload).unwrap_or(Value::Null);
        Err(if error["code"] == "conflict" {
            End::Overrun
        } else {
            End::StreamEnded
        })
    }
}

impl DaemonDump {
    /// Free the daemon's dump slot (it would expire by itself otherwise).
    async fn finish(&self) {
        let body = json!({"v": 1, "id": self.id}).to_string();
        let request = self.client.request(self.done.clone(), body.into());
        let _ = tokio::time::timeout(ASK, request).await;
    }
}

/// Pull `expected` bytes from `source` into `out`, one chunk at a time: the next one is asked for
/// only when the previous one is written. Returns the bytes written (always a gapless prefix of
/// the dump) and how it ended.
async fn pull_dump<S: ChunkSource, W: AsyncWrite + Unpin>(
    source: &mut S,
    out: &mut W,
    hash: &mut DataHash,
    expected: u64,
    interrupted: impl Fn() -> Option<End>,
    progress: impl Fn(u64),
) -> (u64, End) {
    let mut written = 0;
    let mut end = End::Complete;
    while written < expected {
        if let Some(why) = interrupted() {
            end = why;
            break;
        }
        let reply = match source.chunk(written).await {
            Ok(reply) => reply,
            Err(why) => {
                end = why;
                break;
            }
        };
        let room = usize::try_from(expected - written).unwrap_or(usize::MAX);
        let data = match wire::decode_chunk(&reply) {
            Some((offset, data))
                if offset == written
                    && !data.is_empty()
                    && data.len() <= room
                    && data.len().is_multiple_of(2) =>
            {
                data
            }
            _ => {
                end = End::Gap;
                break;
            }
        };
        if out.write_all(data).await.is_err() {
            end = End::Error;
            break;
        }
        hash.update(data);
        written += data.len() as u64;
        progress(written);
    }
    if out.flush().await.is_err() {
        end = End::Error;
    }
    (written, end)
}

fn ctl_subject(device: &str, action: &str) -> Result<String, StartError> {
    subjects::ctl_iqring(device, action).map_err(|e| StartError::Invalid(e.to_string()))
}

struct RingJob {
    id: i64,
    rate: u32,
    center_hz: u64,
    expected: u64,
    wall_ms: u64,
    gaps: u64,
    meta: Meta,
    meta_path: PathBuf,
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll};

    use tokio::io::AsyncReadExt;

    use super::*;

    const PART: usize = 4096;

    /// Serves `total` bytes; `fail` replaces the answer at that offset.
    struct Fake {
        total: u64,
        fail: Option<(u64, Result<u64, End>)>,
        asked: Arc<Mutex<Vec<u64>>>,
    }

    impl Fake {
        fn new(total: u64) -> Self {
            Self {
                total,
                fail: None,
                asked: Arc::default(),
            }
        }
    }

    impl ChunkSource for Fake {
        async fn chunk(&mut self, offset: u64) -> Result<Vec<u8>, End> {
            self.asked.lock().expect("asked").push(offset);
            let len = usize::try_from(self.total - offset).expect("len").min(PART);
            let sent = match self.fail {
                Some((at, answer)) if at == offset => answer?,
                _ => offset,
            };
            Ok(wire::encode_chunk(sent, &vec![7; len]))
        }
    }

    async fn pull<W: AsyncWrite + Unpin>(source: &mut Fake, out: &mut W) -> (u64, End) {
        let total = source.total;
        pull_dump(source, out, &mut DataHash::new(), total, || None, |_| {}).await
    }

    #[tokio::test]
    async fn a_slow_consumer_keeps_one_chunk_in_flight() {
        let mut source = Fake::new(64 * PART as u64);
        let asked = Arc::clone(&source.asked);
        // A pipe that holds less than one chunk stands in for a slow disk.
        let (mut out, mut disk) = tokio::io::duplex(1024);
        let reader = tokio::spawn(async move {
            let mut read = 0u64;
            let mut buf = [0u8; 512];
            loop {
                tokio::time::sleep(Duration::from_micros(200)).await;
                let n = disk.read(&mut buf).await.expect("read");
                if n == 0 {
                    return read;
                }
                read += n as u64;
                let last = asked.lock().expect("asked").last().copied().unwrap_or(0);
                // Never more than the chunk being written (plus the pipe) ahead of the disk.
                assert!(last <= read + 1024, "asked {last}, on disk {read}");
            }
        });
        let result = pull(&mut source, &mut out).await;
        drop(out);
        assert_eq!(result, (64 * PART as u64, End::Complete));
        assert_eq!(reader.await.expect("reader"), 64 * PART as u64);
    }

    #[tokio::test]
    async fn a_gap_an_overrun_and_a_lost_daemon_leave_an_unbroken_prefix() {
        let at = 2 * PART as u64;
        for (answer, end) in [
            (Ok(at + PART as u64), End::Gap),
            (Err(End::Overrun), End::Overrun),
            (Err(End::StreamEnded), End::StreamEnded),
        ] {
            let mut source = Fake::new(8 * PART as u64);
            source.fail = Some((at, answer));
            let mut out = Vec::new();
            assert_eq!(pull(&mut source, &mut out).await, (at, end));
            assert_eq!(out.len() as u64, at);
        }
    }

    /// Fails on write or only on flush.
    struct Broken {
        write: bool,
    }

    impl AsyncWrite for Broken {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(if self.write {
                Err(io::ErrorKind::StorageFull.into())
            } else {
                Ok(buf.len())
            })
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Err(io::ErrorKind::StorageFull.into()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn write_and_flush_errors_are_not_complete() {
        for write in [true, false] {
            let mut source = Fake::new(2 * PART as u64);
            let (_, end) = pull(&mut source, &mut Broken { write }).await;
            assert_eq!(end, End::Error, "write fails: {write}");
        }
    }
}
