//! Wideband IQ ring buffer ("IQ instant replay", ADR-0028).
//!
//! Optional and off by default: with `SUPERHET_IQ_RING_SECONDS` > 0 the daemon keeps the last
//! seconds of the whole sample window in memory as `cu8` (what an RTL-SDR delivers, 2 bytes per
//! sample, so 4.8 MB/s at 2.4 MS/s). The API asks for a dump (`ctl.iqring.dump`) and records the
//! chunks like a window tap.
//!
//! The ring is one pre-allocated byte buffer. A dedicated thread (`sdrd-iqring`) converts the
//! shared IQ blocks into a reused scratch buffer and copies them in under a short lock; nothing
//! is allocated per block or per sample. The thread has its own bounded queue, so a slow ring can
//! never delay the spectrum or VFO path (it drops blocks and counts them instead).
//!
//! The buffer holds 25 % more than the configured window so a dump of the full window does not
//! race the writer: a dump reads faster than the ring fills, but the oldest samples it still has
//! to read would otherwise be overwritten first.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use superhet_device::IqBlock;

/// Longest configurable ring window (seconds).
pub const MAX_SECONDS: u32 = 300;
/// Default and largest `SUPERHET_IQ_RING_MAX_MB`.
pub const DEFAULT_MAX_MB: u64 = 512;
/// See [`DEFAULT_MAX_MB`].
pub const MAX_MAX_MB: u64 = 8192;
/// Smallest ring that is worth allocating.
const MIN_CAPACITY: usize = 1 << 20;
/// Blocks queued between the DSP thread and the ring thread.
const QUEUE_BLOCKS: usize = 64;
/// Wake-up interval of the ring thread to notice a stop request.
const POLL: Duration = Duration::from_millis(100);
/// Bytes of one sample (`cu8`: I and Q).
const SAMPLE_BYTES: u64 = 2;

/// Where the ring is configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IqRingConfig {
    /// Window to keep, seconds; `0` = off.
    pub seconds: u32,
    /// Memory cap for the ring in bytes.
    pub max_bytes: u64,
}

impl Default for IqRingConfig {
    fn default() -> Self {
        Self {
            seconds: 0,
            max_bytes: DEFAULT_MAX_MB * 1024 * 1024,
        }
    }
}

impl IqRingConfig {
    /// Whether the ring runs at all.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.seconds > 0
    }

    /// Bytes to allocate for a device that delivers `rate` samples per second: the window plus
    /// 25 % slack, never more than the cap, even (whole samples).
    #[must_use]
    pub fn capacity(&self, rate: u32) -> usize {
        let wanted = u64::from(self.seconds) * u64::from(rate) * SAMPLE_BYTES * 5 / 4;
        let bytes = wanted.min(self.max_bytes).max(MIN_CAPACITY as u64);
        usize::try_from(bytes & !1).unwrap_or(usize::MAX & !1)
    }
}

/// Why a dump cannot be planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RingError {
    /// Nothing buffered yet.
    #[error("the IQ ring holds nothing yet")]
    Empty,
    /// Another dump is running.
    #[error("an IQ dump is already running")]
    Busy,
    /// The requested data was overwritten while reading.
    #[error("the dumped data was overwritten")]
    Overwritten,
}

/// One block as stored: where it sits in the byte stream and what it was.
#[derive(Debug, Clone, Copy)]
struct Seg {
    /// Absolute byte offset of its first byte (bytes ever written before it).
    abs: u64,
    len: usize,
    /// Wall clock at the end of the block, Unix nanoseconds.
    end_ns: u64,
    center_hz: u64,
    rate: u32,
}

struct Inner {
    buf: Vec<u8>,
    /// Bytes ever written.
    total: u64,
    segs: VecDeque<Seg>,
}

/// A dump that was planned and can be read with [`IqRing::read`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DumpPlan {
    /// First byte (absolute offset).
    pub abs_start: u64,
    /// End (exclusive, absolute offset).
    pub abs_end: u64,
    /// Sample rate of the data.
    pub rate: u32,
    /// Centre frequency of the data.
    pub center_hz: u64,
    /// Wall clock of the first sample, Unix nanoseconds.
    pub start_unix_ns: u64,
    /// Wall time the data spans, milliseconds (more than the sample time when blocks were lost).
    pub wall_ms: u64,
}

impl DumpPlan {
    /// Bytes to send.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.abs_end - self.abs_start
    }
}

/// What the ring holds right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Status {
    /// Allocated bytes.
    pub capacity_bytes: u64,
    /// Seconds of the current tuning that a dump would return at most.
    pub dumpable_seconds: f64,
    /// Rate of the newest block (0 before the first).
    pub rate: u32,
    /// Centre of the newest block.
    pub center_hz: u64,
    /// A dump is running.
    pub dumping: bool,
}

/// The shared ring.
pub struct IqRing {
    config: IqRingConfig,
    capacity: usize,
    inner: Mutex<Inner>,
    dumping: AtomicBool,
    dropped: AtomicU64,
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// Resets the dump flag when a dump ends.
pub struct DumpGuard(Arc<IqRing>);

impl Drop for DumpGuard {
    fn drop(&mut self) {
        self.0.dumping.store(false, Ordering::Release);
    }
}

impl IqRing {
    /// Allocate a ring for a device running at `rate`.
    #[must_use]
    pub fn new(config: IqRingConfig, rate: u32) -> Arc<Self> {
        let capacity = config.capacity(rate);
        Arc::new(Self {
            config,
            capacity,
            inner: Mutex::new(Inner {
                // Zeroed pages are committed lazily by the OS: the RAM is used as it fills.
                buf: vec![0; capacity],
                total: 0,
                segs: VecDeque::new(),
            }),
            dumping: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Configured window in seconds.
    #[must_use]
    pub fn seconds(&self) -> u32 {
        self.config.seconds
    }

    /// Blocks the ring thread had to drop because it lagged.
    #[must_use]
    pub fn dropped_blocks(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Store encoded `cu8` bytes of one block (even length).
    fn store(&self, data: &[u8], center_hz: u64, rate: u32, end_ns: u64) {
        let capacity = self.capacity;
        // A block larger than the ring keeps its newest part.
        let data = &data[data.len().saturating_sub(capacity) & !1..];
        let mut inner = self.lock();
        let at = usize::try_from(inner.total % capacity as u64).unwrap_or(0);
        let first = data.len().min(capacity - at);
        inner.buf[at..at + first].copy_from_slice(&data[..first]);
        inner.buf[..data.len() - first].copy_from_slice(&data[first..]);
        let abs = inner.total;
        inner.total += data.len() as u64;
        inner.segs.push_back(Seg {
            abs,
            len: data.len(),
            end_ns,
            center_hz,
            rate,
        });
        let oldest = inner.total.saturating_sub(capacity as u64);
        while inner
            .segs
            .front()
            .is_some_and(|s| s.abs + s.len as u64 <= oldest)
        {
            inner.segs.pop_front();
        }
    }

    /// Current fill state.
    #[must_use]
    pub fn status(&self) -> Status {
        let inner = self.lock();
        let (rate, center_hz, run) = Self::run(&inner, self.capacity);
        let usable = run.map_or(0, |(start, _)| inner.total - start);
        let limit = (self.capacity as u64) * 4 / 5;
        let seconds = if rate == 0 {
            0.0
        } else {
            usable.min(limit) as f64 / SAMPLE_BYTES as f64 / f64::from(rate)
        };
        Status {
            capacity_bytes: self.capacity as u64,
            dumpable_seconds: seconds,
            rate,
            center_hz,
            dumping: self.dumping.load(Ordering::Acquire),
        }
    }

    /// The newest run of blocks with one centre and rate: `(rate, centre, (first valid absolute
    /// byte, index of its segment))`.
    fn run(inner: &Inner, capacity: usize) -> (u32, u64, Option<(u64, usize)>) {
        let Some(last) = inner.segs.back() else {
            return (0, 0, None);
        };
        let mut first = inner.segs.len() - 1;
        while first > 0 {
            let before = &inner.segs[first - 1];
            if before.center_hz != last.center_hz || before.rate != last.rate {
                break;
            }
            first -= 1;
        }
        let oldest = inner.total.saturating_sub(capacity as u64);
        let start = inner.segs[first].abs.max(oldest);
        (last.rate, last.center_hz, Some((start, first)))
    }

    /// Claim the single dump slot and describe the last `seconds` of the current tuning.
    ///
    /// # Errors
    /// [`RingError::Busy`] while another dump runs, [`RingError::Empty`] without data.
    pub fn plan(self: &Arc<Self>, seconds: u32) -> Result<(DumpPlan, DumpGuard), RingError> {
        if self
            .dumping
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(RingError::Busy);
        }
        let guard = DumpGuard(Arc::clone(self));
        let inner = self.lock();
        let (rate, center_hz, run) = Self::run(&inner, self.capacity);
        let (run_start, first) = run.ok_or(RingError::Empty)?;
        let abs_end = inner.total;
        // Whole samples, at most the configured window and 80 % of the buffer.
        let want = u64::from(seconds.clamp(1, self.config.seconds.max(1)))
            * u64::from(rate)
            * SAMPLE_BYTES;
        let want = want.min(self.capacity as u64 * 4 / 5);
        let abs_start = abs_end.saturating_sub(want).max(run_start);
        if abs_end <= abs_start {
            return Err(RingError::Empty);
        }
        let dur_ns = |bytes: u64| bytes * 1_000_000_000 / SAMPLE_BYTES / u64::from(rate.max(1));
        let end_ns = inner.segs.back().map_or(0, |s| s.end_ns);
        // The segment that holds the first byte, to know when that sample arrived.
        let seg = inner
            .segs
            .iter()
            .skip(first)
            .find(|s| s.abs + s.len as u64 > abs_start)
            .copied()
            .ok_or(RingError::Empty)?;
        let seg_start_ns = seg.end_ns.saturating_sub(dur_ns(seg.len as u64));
        let start_unix_ns = seg_start_ns + dur_ns(abs_start - seg.abs);
        let wall_ms = end_ns.saturating_sub(start_unix_ns) / 1_000_000;
        Ok((
            DumpPlan {
                abs_start,
                abs_end,
                rate,
                center_hz,
                start_unix_ns,
                wall_ms,
            },
            guard,
        ))
    }

    /// Copy up to `max` bytes starting at absolute offset `abs` into `out` (cleared first).
    ///
    /// # Errors
    /// [`RingError::Overwritten`] when the writer has already reused that part of the buffer.
    pub fn read(&self, abs: u64, max: usize, out: &mut Vec<u8>) -> Result<(), RingError> {
        out.clear();
        let inner = self.lock();
        let oldest = inner.total.saturating_sub(self.capacity as u64);
        if abs < oldest {
            return Err(RingError::Overwritten);
        }
        let available = usize::try_from(inner.total - abs).unwrap_or(usize::MAX);
        let n = max.min(available) & !1;
        let at = usize::try_from(abs % self.capacity as u64).unwrap_or(0);
        let first = n.min(self.capacity - at);
        out.extend_from_slice(&inner.buf[at..at + first]);
        out.extend_from_slice(&inner.buf[..n - first]);
        Ok(())
    }
}

/// Sending end for the ring thread; cloneable and never blocking.
#[derive(Clone)]
pub struct RingFeed {
    tx: SyncSender<Arc<IqBlock>>,
    ring: Arc<IqRing>,
}

impl RingFeed {
    /// Offer a block; dropped and counted when the ring thread lags.
    pub fn send(&self, block: &Arc<IqBlock>) {
        if let Err(TrySendError::Full(_)) = self.tx.try_send(Arc::clone(block)) {
            self.ring.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The running ring thread; dropping it stops and joins the thread.
pub struct IqRecorder {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl IqRecorder {
    /// Start the thread that fills `ring`; returns it with the feed the DSP thread sends to.
    ///
    /// # Errors
    /// Fails if the thread cannot be spawned.
    pub fn start(ring: Arc<IqRing>) -> std::io::Result<(Self, RingFeed)> {
        let (tx, rx) = mpsc::sync_channel::<Arc<IqBlock>>(QUEUE_BLOCKS);
        let stop = Arc::new(AtomicBool::new(false));
        let feed = RingFeed {
            tx,
            ring: Arc::clone(&ring),
        };
        let thread = {
            let stop = Arc::clone(&stop);
            std::thread::Builder::new()
                .name("sdrd-iqring".into())
                .spawn(move || {
                    let mut scratch: Vec<u8> = Vec::new();
                    while !stop.load(Ordering::Acquire) {
                        match rx.recv_timeout(POLL) {
                            Ok(block) => {
                                encode_cu8(&block, &mut scratch);
                                ring.store(&scratch, block.center_hz, block.sample_rate, now_ns());
                            }
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })?
        };
        Ok((
            Self {
                stop,
                thread: Some(thread),
            },
            feed,
        ))
    }
}

impl Drop for IqRecorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::warn!("iq ring thread panicked");
        }
    }
}

/// Bytes per published dump chunk (NATS allows 1 MiB messages).
const DUMP_CHUNK: usize = 64 * 1024;
/// Dump pace in bytes per second. Core NATS is lossy and a slow subscriber is cut off by the
/// server, so the dump is paced well below what the bus can carry (about 5x real time at
/// 2.4 MS/s).
const DUMP_BYTES_PER_SECOND: u64 = 24 * 1024 * 1024;

/// Publish the planned part of the ring on `subject` in order, paced. `guard` keeps the dump
/// slot until the last chunk is out. Returns the bytes sent (less than the plan when the writer
/// overran the reader or the bus failed).
pub async fn publish_dump(
    client: async_nats::Client,
    subject: String,
    ring: Arc<IqRing>,
    plan: DumpPlan,
    guard: DumpGuard,
) -> u64 {
    let started = tokio::time::Instant::now();
    let mut pos = plan.abs_start;
    while pos < plan.abs_end {
        let want = usize::try_from(plan.abs_end - pos)
            .unwrap_or(usize::MAX)
            .min(DUMP_CHUNK);
        // One 64 KiB buffer per chunk, handed to NATS without a second copy.
        let mut chunk = Vec::with_capacity(want);
        if let Err(err) = ring.read(pos, want, &mut chunk) {
            tracing::warn!(%err, sent = pos - plan.abs_start, "IQ dump aborted");
            break;
        }
        if chunk.is_empty() {
            break;
        }
        pos += chunk.len() as u64;
        if let Err(err) = client.publish(subject.clone(), chunk.into()).await {
            tracing::warn!(%err, "IQ dump publish failed");
            break;
        }
        let due = started
            + Duration::from_secs_f64((pos - plan.abs_start) as f64 / DUMP_BYTES_PER_SECOND as f64);
        tokio::time::sleep_until(due).await;
    }
    drop(guard);
    pos - plan.abs_start
}

/// Convert a block to interleaved `cu8` in `out` (its capacity is reused between blocks).
fn encode_cu8(block: &IqBlock, out: &mut Vec<u8>) {
    out.clear();
    out.resize(block.samples.len() * 2, 0);
    for (dst, s) in out.as_chunks_mut::<2>().0.iter_mut().zip(&block.samples) {
        // `as u8` saturates (and maps NaN to 0), so no clamp is needed; adding 128 and
        // truncating rounds to nearest, which vectorises where `round()` does not.
        dst[0] = (s.re * 127.5 + 128.0) as u8;
        dst[1] = (s.im * 127.5 + 128.0) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use superhet_device::Complex32;

    fn ring(seconds: u32, rate: u32, max_mb: u64) -> Arc<IqRing> {
        IqRing::new(
            IqRingConfig {
                seconds,
                max_bytes: max_mb * 1024 * 1024,
            },
            rate,
        )
    }

    /// A ring with an exact small capacity (the minimum is 1 MiB, so tests use a 1 MiB ring).
    fn small() -> Arc<IqRing> {
        ring(1, 400_000, 1) // 400k * 2 * 1.25 = 1 MB -> capped at 1 MiB
    }

    fn push(ring: &IqRing, samples: usize, fill: u8, center: u64, rate: u32, end_ns: u64) {
        let data = vec![fill; samples * 2];
        ring.store(&data, center, rate, end_ns);
    }

    #[test]
    fn capacity_is_the_window_plus_slack_within_the_cap() {
        let cfg = IqRingConfig {
            seconds: 60,
            max_bytes: 512 * 1024 * 1024,
        };
        // 60 s at 2.4 MS/s cu8 = 288 MB, plus 25 %.
        assert_eq!(cfg.capacity(2_400_000), 360_000_000);
        // The cap wins.
        let tight = IqRingConfig {
            seconds: 300,
            ..cfg
        };
        assert_eq!(tight.capacity(2_400_000), 512 * 1024 * 1024);
        assert!(!IqRingConfig::default().enabled());
    }

    #[test]
    fn dump_returns_the_newest_samples_in_order_across_the_wrap() {
        let ring = small();
        let cap = ring.capacity;
        // Fill 1.5 times with a counter pattern in 100 kB blocks.
        let mut n = 0u8;
        let mut written = 0usize;
        while written < cap * 3 / 2 {
            push(&ring, 50_000, n, 100, 400_000, (written as u64 + 1) * 1000);
            n = n.wrapping_add(1);
            written += 100_000;
        }
        let (plan, _guard) = ring.plan(1).expect("plan");
        assert_eq!(plan.rate, 400_000);
        assert_eq!(plan.center_hz, 100);
        // 1 s at 400 kS/s = 800 kB, limited to 80 % of the ring.
        assert_eq!(plan.bytes(), (cap as u64 * 4 / 5).min(800_000));
        let mut out = Vec::new();
        let mut all = Vec::new();
        let mut pos = plan.abs_start;
        while pos < plan.abs_end {
            ring.read(pos, 65_536, &mut out).expect("read");
            pos += out.len() as u64;
            all.extend_from_slice(&out);
        }
        assert_eq!(all.len() as u64, plan.bytes());
        // Blocks are constant-filled with an incrementing byte: the tail must match.
        let last_block = (written / 100_000 - 1) as u8;
        assert!(all[all.len() - 100_000..].iter().all(|b| *b == last_block));
        assert!(all[..2].iter().all(|b| *b == last_block.wrapping_sub(7)));
    }

    #[test]
    fn a_retune_starts_a_new_run_and_only_that_run_is_dumped() {
        let ring = small();
        push(&ring, 100_000, 1, 100, 400_000, 1_000_000_000);
        push(&ring, 100_000, 2, 200, 400_000, 1_250_000_000);
        push(&ring, 100_000, 3, 200, 400_000, 1_500_000_000);
        let (plan, _g) = ring.plan(60).expect("plan");
        assert_eq!(plan.center_hz, 200);
        assert_eq!(plan.bytes(), 400_000);
        let mut out = Vec::new();
        ring.read(plan.abs_start, 1_000_000, &mut out)
            .expect("read");
        assert!(out.iter().all(|b| *b != 1));
        // Wall time covers both blocks (0.25 s each: 100k samples at 400 kS/s).
        assert_eq!(plan.wall_ms, 500);
    }

    #[test]
    fn one_dump_at_a_time_and_empty_ring() {
        let ring = small();
        assert_eq!(ring.plan(1).err(), Some(RingError::Empty));
        push(&ring, 1000, 7, 1, 400_000, 10);
        let first = ring.plan(1).expect("plan");
        assert_eq!(ring.plan(1).err(), Some(RingError::Busy));
        assert!(ring.status().dumping);
        drop(first);
        assert!(ring.plan(1).is_ok());
    }

    #[test]
    fn reading_overwritten_data_is_refused() {
        let ring = small();
        push(&ring, 1000, 7, 1, 400_000, 10);
        let (plan, _g) = ring.plan(1).expect("plan");
        let cap = ring.capacity;
        let mut written = 0;
        while written < cap + 1000 {
            push(&ring, 50_000, 9, 1, 400_000, 20);
            written += 100_000;
        }
        let mut out = Vec::new();
        assert_eq!(
            ring.read(plan.abs_start, 10, &mut out),
            Err(RingError::Overwritten)
        );
    }

    #[test]
    fn status_reports_the_dumpable_window() {
        let ring = small();
        assert_eq!(ring.status().rate, 0);
        push(&ring, 200_000, 7, 1, 400_000, 10); // 0.5 s
        let s = ring.status();
        assert_eq!((s.rate, s.center_hz), (400_000, 1));
        assert!((s.dumpable_seconds - 0.5).abs() < 1e-9, "{s:?}");
    }

    #[test]
    fn the_thread_fills_the_ring_from_blocks() {
        let ring = small();
        let (recorder, feed) = IqRecorder::start(Arc::clone(&ring)).expect("thread");
        let block = Arc::new(IqBlock {
            center_hz: 433_000_000,
            sample_rate: 400_000,
            tuning_epoch: 0,
            samples: vec![Complex32::new(1.0, -1.0); 4096],
        });
        feed.send(&block);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ring.status().rate == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let (plan, _g) = ring.plan(1).expect("plan");
        let mut out = Vec::new();
        ring.read(plan.abs_start, 16, &mut out).expect("read");
        // Full scale: +1.0 -> 255, -1.0 -> 0.
        assert_eq!(&out[..4], &[255, 0, 255, 0]);
        drop(recorder);
    }
}
