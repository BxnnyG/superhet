//! IQ instant replay: save the last seconds of the daemon's wideband IQ ring as a SigMF
//! recording (ADR-0028, `docs/recordings.md`).
//!
//! The ring lives in `superhet-sdrd` (`SUPERHET_IQ_RING_SECONDS`, off by default). This side asks
//! the daemon for a dump (`ctl.iqring.dump`), which publishes the bytes on a tap subject, and
//! writes them like a window recording. The dump is finite: the recording ends when the announced
//! number of bytes has arrived, or when the data stops.

use super::*;

/// The dump ends when no chunk arrives for this long.
const DUMP_IDLE: Duration = Duration::from_secs(6);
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
        let data_subject =
            subjects::tap(&req.device, &tap_id).map_err(|e| StartError::Invalid(e.to_string()))?;
        // Subscribe before asking so the first chunk is not lost.
        let sub = client.subscribe(data_subject).await.map_err(internal)?;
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
            meta,
            meta_path,
        };
        tokio::spawn(async move {
            manager.run_ring(job, file, sub, stop_rx, shared).await;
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
        mut sub: async_nats::Subscriber,
        mut stop: watch::Receiver<Option<Stop>>,
        shared: Arc<Shared>,
    ) {
        let RingJob {
            id,
            rate,
            center_hz,
            expected,
            wall_ms,
            meta,
            meta_path,
        } = job;
        let mut hash = DataHash::new();
        let mut written: u64 = 0;
        let mut reason = "complete";
        let mut failed = false;
        let mut check = tokio::time::interval(Duration::from_secs(1));
        let mut last_data = std::time::Instant::now();
        while written < expected {
            tokio::select! {
                _ = stop.changed() => { reason = "stopped"; break; }
                _ = check.tick() => {
                    if self.quota_exhausted() { reason = "quota"; break; }
                    if last_data.elapsed() > DUMP_IDLE { reason = "stream_ended"; break; }
                }
                msg = sub.next() => {
                    let Some(msg) = msg else { reason = "stream_ended"; break; };
                    last_data = std::time::Instant::now();
                    let room = usize::try_from(expected - written).unwrap_or(usize::MAX);
                    let take = msg.payload.len().min(room);
                    let take = take - take % 2;
                    if take > 0 {
                        let chunk = &msg.payload[..take];
                        if file.write_all(chunk).await.is_err() { failed = true; reason = "error"; break; }
                        hash.update(chunk);
                        written += take as u64;
                        shared.bytes.store(written, Ordering::Relaxed);
                        shared.duration_ms.store(written / 2 * 1000 / u64::from(rate.max(1)), Ordering::Relaxed);
                    }
                }
            }
        }
        drop(sub);
        let _ = file.flush().await;
        drop(file);
        let samples = written / 2;
        let duration_ms = samples * 1000 / u64::from(rate.max(1));
        // Share of the wall time the ring covered that ended up in the file: blocks the daemon
        // lost before the ring and chunks the bus lost on the way both count against it.
        let completeness = if wall_ms == 0 {
            100.0
        } else {
            ((duration_ms as f64 / wall_ms as f64) * 100.0)
                .clamp(0.0, 100.0)
                .round()
        };
        tracing::info!(id, written, expected, reason, "IQ replay written");
        let digest = hash.finish_hex();
        let doc = meta.to_json(Some(samples), Some(&digest));
        let _ = tokio::fs::write(&meta_path, doc.to_string()).await;
        let info = json!({
            "datatype": "cu8", "sample_rate": rate, "samples": samples, "sha512": digest,
            "end_reason": reason, "completeness_percent": completeness, "source": "ring",
            "center_hz": center_hz, "expected_bytes": expected,
        });
        self.finish(id, Kind::Iq, failed, samples == 0, duration_ms, info)
            .await;
    }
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
    meta: Meta,
    meta_path: PathBuf,
}
