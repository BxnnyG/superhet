//! Device → FFT → quantised spectrum frames, on a dedicated OS thread.
//!
//! The IQ path never blocks: the device thread drops blocks when this thread lags, and the
//! frame sink is a plain callback that must itself never block (see `publish`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use superhet_bus::spectrum::SpectrumFrame;
use superhet_device::{Device, DeviceControl, IqStream};
use superhet_dsp::{SpectrumConfig, SpectrumError, SpectrumProcessor};

use crate::audio::IqTap;
use crate::config::SpectrumSettings;
use crate::metrics;
use crate::overload::{OverloadMonitor, OverloadStatus};
use crate::source::{Source, SourceControl};
use crate::zoom::ZoomEngine;

/// Blocks buffered between device thread and DSP thread.
const QUEUE_BLOCKS: usize = 16;
/// Blocks thrown away after a retune while the front end settles.
const SETTLE_BLOCKS: usize = 1;
/// How often the thread looks for a stop request while no block arrives.
const POLL: Duration = Duration::from_millis(100);
/// Interval for reporting dropped IQ blocks.
const DROP_REPORT: Duration = Duration::from_secs(5);

/// Pipeline start-up failure.
#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    /// Device error.
    #[error(transparent)]
    Device(#[from] superhet_device::Error),
    /// Invalid spectrum settings.
    #[error("invalid spectrum settings: {0}")]
    Spectrum(#[from] SpectrumError),
    /// Thread creation failed.
    #[error("cannot spawn dsp thread: {0}")]
    Spawn(#[from] std::io::Error),
}

/// A running pipeline; dropping it stops the device and joins the DSP thread.
pub struct Pipeline {
    control: Arc<SourceControl>,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    overload: Arc<OverloadStatus>,
}

/// Clears the flags when the DSP thread ends, even by panic.
struct RunningGuard {
    running: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        self.alive.store(false, Ordering::Release);
    }
}

/// The open device and its stream; dropping it stops the device.
struct Live {
    device: Box<dyn Device>,
    stream: IqStream,
}

impl Live {
    fn start(mut device: Box<dyn Device>) -> Result<Self, superhet_device::Error> {
        let stream = device.start(QUEUE_BLOCKS)?;
        Ok(Self { device, stream })
    }

    /// Close the stream first, so the producer sees the consumer is gone, then the device.
    fn close(self) {
        let Self { mut device, stream } = self;
        drop(stream);
        device.stop();
    }
}

impl Pipeline {
    /// Flag that is true while samples arrive from the device.
    #[must_use]
    pub fn running_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.running)
    }

    /// Flag that is true while the DSP thread (which also reopens the source) exists.
    #[must_use]
    pub fn alive_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.alive)
    }

    /// ADC overload state, updated by the DSP thread every few seconds.
    #[must_use]
    pub fn overload(&self) -> Arc<OverloadStatus> {
        Arc::clone(&self.overload)
    }

    /// Handle for changing the device settings; stays valid across reopens of the source.
    #[must_use]
    pub fn control(&self) -> Arc<dyn DeviceControl> {
        Arc::clone(&self.control) as Arc<dyn DeviceControl>
    }

    /// Start streaming from `source` and call `sink` with each encoded [`SpectrumFrame`].
    /// Every IQ block is also offered (as a shared `Arc`, not copied) to `tap` if given; a lagging
    /// tap drops blocks and never delays the spectrum path. `zoom` computes the leased zoom
    /// spectrum on the same thread (it costs nothing while no slice is requested).
    ///
    /// A stream that ends or falls silent is reopened with backoff; the control handle, and with
    /// it everything built on it, survives.
    ///
    /// # Errors
    /// Fails if the settings are invalid or the thread cannot be created.
    pub fn start(
        source: Source,
        settings: &SpectrumSettings,
        mut sink: impl FnMut(Vec<u8>) + Send + 'static,
        tap: Option<IqTap>,
        mut zoom: Option<ZoomEngine>,
    ) -> Result<Self, PipelineError> {
        let Source {
            device,
            control,
            mut open,
            timing,
        } = source;
        let mut processor = SpectrumProcessor::new(SpectrumConfig {
            fft_size: settings.fft_size,
            bins: settings.bins,
            fps: settings.fps,
            sample_rate: control.state().sample_rate,
        })?;
        let (min_db, max_db) = (settings.min_db, settings.max_db);
        let mut live = match device.map(Live::start) {
            Some(Ok(live)) => Some(live),
            Some(Err(err)) => {
                tracing::error!(error = %err, "cannot start the sample stream; retrying");
                control.lost(&err.to_string());
                None
            }
            None => None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(live.is_some()));
        let alive = Arc::new(AtomicBool::new(true));
        let guard = RunningGuard {
            running: Arc::clone(&running),
            alive: Arc::clone(&alive),
        };
        let overload_status = Arc::new(OverloadStatus::default());
        let overload_out = Arc::clone(&overload_status);
        let thread_control = Arc::clone(&control);
        let thread_stop = Arc::clone(&stop);
        let thread_running = Arc::clone(&running);
        let thread = std::thread::Builder::new()
            .name("sdrd-dsp".into())
            .spawn(move || {
                let _guard = guard;
                let control = thread_control;
                let mut epoch = 0u64;
                let mut settle = 0usize;
                let mut last_report = std::time::Instant::now();
                let mut reported_drops = 0;
                // Blocks dropped by the streams of earlier devices.
                let mut drop_base = 0;
                let mut overload = OverloadMonitor::new();
                let mut backoff = timing.backoff_min;
                let mut last_block = Instant::now();
                while !thread_stop.load(Ordering::Acquire) {
                    let Some(current) = &live else {
                        if !pause(backoff, &thread_stop) {
                            break;
                        }
                        backoff = (backoff * 2).min(timing.backoff_max);
                        control.attempt();
                        metrics::global().reopen_attempt();
                        let opened = open().and_then(|device| {
                            control.attach(device.control());
                            Live::start(device)
                        });
                        match opened {
                            Ok(next) => {
                                live = Some(next);
                                last_block = Instant::now();
                            }
                            Err(err) => {
                                tracing::debug!(error = %err, "reopening the source failed");
                                control.lost(&err.to_string());
                            }
                        }
                        continue;
                    };
                    let block = match current.stream.blocks.recv_timeout(POLL) {
                        Ok(block) => block,
                        Err(error) => {
                            let reason = match error {
                                RecvTimeoutError::Disconnected => "the sample stream ended",
                                RecvTimeoutError::Timeout
                                    if last_block.elapsed() >= timing.stall =>
                                {
                                    "the source stopped delivering samples"
                                }
                                RecvTimeoutError::Timeout => continue,
                            };
                            tracing::error!(reason, "no signal from the receiver; reopening");
                            thread_running.store(false, Ordering::Release);
                            drop_base += current.stream.dropped_blocks();
                            control.lost(reason);
                            metrics::global().source_lost();
                            if let Some(lost) = live.take() {
                                lost.close();
                            }
                            continue;
                        }
                    };
                    last_block = Instant::now();
                    if !thread_running.swap(true, Ordering::AcqRel) || control.outage().is_some() {
                        backoff = timing.backoff_min;
                        if let Some(outage) = control.delivering() {
                            tracing::info!(attempts = outage.attempts, "signal is back");
                        }
                    }
                    let mut block = block;
                    block.tuning_epoch += control.epoch_base();
                    let block = Arc::new(block);
                    let dropped = drop_base + current.stream.dropped_blocks();
                    let counters = metrics::global();
                    counters.block_processed(block.samples.len());
                    counters.set_device_dropped_blocks(dropped);
                    if let Some(tap) = &tap {
                        tap.send(&block);
                    }
                    if block.tuning_epoch != epoch
                        || block.sample_rate != processor.config().sample_rate
                    {
                        // Retuned: drop averaging/overlap state and the first block(s), which
                        // may still hold the front end's settling transient.
                        if let Some(zoom) = &mut zoom {
                            zoom.reset();
                        }
                        if processor.set_sample_rate(block.sample_rate).is_err() {
                            continue;
                        }
                        epoch = block.tuning_epoch;
                        settle = SETTLE_BLOCKS;
                    }
                    if settle > 0 {
                        settle -= 1;
                        continue;
                    }
                    overload.observe(&block.samples, &overload_out);
                    if let Some(zoom) = &mut zoom {
                        zoom.process(&block.samples, block.center_hz, block.sample_rate);
                    }
                    for frame in processor.push(&block.samples) {
                        let quantised = SpectrumFrame::quantize(
                            block.center_hz,
                            block.sample_rate,
                            now_us(),
                            min_db,
                            max_db,
                            &frame,
                        );
                        sink(quantised.encode());
                    }
                    if last_report.elapsed() >= DROP_REPORT {
                        last_report = Instant::now();
                        if dropped != reported_drops {
                            tracing::warn!(
                                total = dropped,
                                "dropped IQ blocks (DSP thread is lagging)"
                            );
                            reported_drops = dropped;
                        }
                    }
                }
                if let Some(live) = live.take() {
                    live.close();
                }
                tracing::info!("dsp thread exiting");
            })?;
        Ok(Self {
            control,
            thread: Some(thread),
            stop,
            running,
            alive,
            overload: overload_status,
        })
    }
}

/// Sleep in short slices; `false` if the pipeline is being stopped.
fn pause(duration: Duration, stop: &AtomicBool) -> bool {
    let until = Instant::now() + duration;
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= until {
            return true;
        }
        std::thread::sleep((until - now).min(POLL));
    }
    false
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::warn!("dsp thread panicked");
        }
    }
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc::channel;

    /// Write a cu8 file with a complex tone at `offset_hz`.
    fn write_tone(tag: &str, offset_hz: f64, rate: u32, samples: usize) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "superhet-sdrd-tone-{tag}-{}.cu8",
            std::process::id()
        ));
        let mut bytes = Vec::with_capacity(samples * 2);
        for i in 0..samples {
            let ph = std::f64::consts::TAU * offset_hz * i as f64 / f64::from(rate);
            bytes.push((127.5 + 127.0 * ph.cos()).round() as u8);
            bytes.push((127.5 + 127.0 * ph.sin()).round() as u8);
        }
        std::fs::File::create(&path)
            .and_then(|mut f| f.write_all(&bytes))
            .expect("write fixture");
        path
    }

    #[test]
    fn file_device_produces_spectrum_frames_with_tone_in_expected_bin() {
        let rate = 1_024_000;
        // 50 kHz offset, 1024 bins over 1.024 MHz = 1 kHz per bin → bin 512 + 50.
        let path = write_tone("basic", 50_000.0, rate, 8 * 4096);
        let spec = format!(
            "file:{}?format=cu8&rate={rate}&freq=433920000&block=4096",
            path.display()
        );
        let source = Source::from_spec(&spec).expect("source");
        let settings = SpectrumSettings {
            fft_size: 4096,
            bins: 1024,
            fps: 50.0,
            min_db: -120.0,
            max_db: 0.0,
        };
        let (tx, rx) = channel();
        let pipeline = Pipeline::start(
            source,
            &settings,
            move |frame| {
                let _ = tx.send(frame);
            },
            None,
            None,
        )
        .expect("start");
        let bytes = rx.recv_timeout(Duration::from_secs(5)).expect("frame");
        drop(pipeline);
        let _ = std::fs::remove_file(path);

        let frame = SpectrumFrame::decode(&bytes).expect("decode");
        assert_eq!(frame.center_hz, 433_920_000);
        assert_eq!(frame.sample_rate, rate);
        assert_eq!(frame.bins.len(), 1024);
        let peak = frame
            .bins
            .iter()
            .enumerate()
            .max_by_key(|(_, q)| **q)
            .map(|(i, _)| i)
            .expect("bins");
        assert_eq!(peak, 512 + 50);
        assert!(frame.db(peak).expect("db") > -3.0);
    }

    #[test]
    fn retune_switches_frames_to_new_center_without_mixing() {
        let rate = 1_024_000;
        let path = write_tone("retune", 50_000.0, rate, 8 * 4096);
        let spec = format!(
            "file:{}?format=cu8&rate={rate}&freq=433920000&block=4096",
            path.display()
        );
        let source = Source::from_spec(&spec).expect("source");
        let settings = SpectrumSettings {
            fft_size: 4096,
            bins: 1024,
            fps: 50.0,
            min_db: -120.0,
            max_db: 0.0,
        };
        let (tx, rx) = channel();
        let pipeline = Pipeline::start(
            source,
            &settings,
            move |frame| {
                let _ = tx.send(frame);
            },
            None,
            None,
        )
        .expect("start");
        let first = rx.recv_timeout(Duration::from_secs(5)).expect("frame");
        assert_eq!(
            SpectrumFrame::decode(&first).expect("decode").center_hz,
            433_920_000
        );

        let state = pipeline
            .control()
            .apply(&superhet_device::TuneRequest {
                center_hz: Some(145_500_000),
                ..superhet_device::TuneRequest::default()
            })
            .expect("retune");
        assert_eq!(state.tuning_epoch, 1);

        // Frames queued before the retune keep their old centre; once the new centre shows up
        // it must stay, with the tone still in the same bin.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut new_frames = 0;
        while new_frames < 5 {
            assert!(
                std::time::Instant::now() < deadline,
                "no frames after retune"
            );
            let bytes = rx.recv_timeout(Duration::from_secs(5)).expect("frame");
            let frame = SpectrumFrame::decode(&bytes).expect("decode");
            if frame.center_hz == 145_500_000 {
                new_frames += 1;
                assert_eq!(frame.sample_rate, rate);
            } else {
                assert_eq!(new_frames, 0, "old centre after new centre");
            }
        }
        drop(pipeline);
        let _ = std::fs::remove_file(path);
    }

    fn settings() -> SpectrumSettings {
        SpectrumSettings {
            fft_size: 4096,
            bins: 1024,
            fps: 50.0,
            min_db: -120.0,
            max_db: 0.0,
        }
    }

    fn quick() -> crate::source::Timing {
        crate::source::Timing {
            stall: Duration::from_millis(400),
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(100),
        }
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_source_that_ends_is_reopened_with_the_same_tuning() {
        let rate = 1_024_000;
        let path = write_tone("comeback", 50_000.0, rate, 8 * 4096);
        let whole = std::fs::read(&path).expect("fixture");
        let spec = format!(
            "file:{}?format=cu8&rate={rate}&freq=433920000&block=4096",
            path.display()
        );
        let mut source = Source::from_spec(&spec).expect("source");
        source.timing = quick();
        let (tx, rx) = channel();
        let pipeline = Pipeline::start(
            source,
            &settings(),
            move |frame| {
                let _ = tx.send(frame);
            },
            None,
            None,
        )
        .expect("start");
        let control = pipeline.control();
        let running = pipeline.running_flag();
        rx.recv_timeout(Duration::from_secs(5)).expect("frame");

        // The recording is cut off: the reader fails and the source cannot be reopened.
        std::fs::File::create(&path).expect("truncate");
        wait_until("outage with attempts", || {
            control.outage().is_some_and(|o| o.attempts >= 3)
        });
        assert!(!running.load(Ordering::Acquire));
        let tuned = control
            .apply(&superhet_device::TuneRequest {
                center_hz: Some(145_500_000),
                ..superhet_device::TuneRequest::default()
            })
            .expect("tuning is kept while there is no signal");
        while rx.try_recv().is_ok() {}

        std::fs::write(&path, &whole).expect("restore");
        wait_until("signal back", || control.outage().is_none());
        assert!(running.load(Ordering::Acquire));
        let bytes = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("frame again");
        let frame = SpectrumFrame::decode(&bytes).expect("decode");
        assert_eq!(frame.center_hz, 145_500_000);
        assert!(control.state().tuning_epoch >= tuned.tuning_epoch);
        drop(pipeline);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_source_missing_at_start_is_picked_up_later() {
        let rate = 1_024_000;
        let path = std::env::temp_dir().join(format!(
            "superhet-sdrd-tone-late-{}.cu8",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let spec = format!(
            "file:{}?format=cu8&rate={rate}&freq=433920000&block=4096",
            path.display()
        );
        let mut source = Source::from_spec(&spec).expect("a missing file is not fatal");
        source.timing = quick();
        let (tx, rx) = channel();
        let pipeline = Pipeline::start(
            source,
            &settings(),
            move |frame| {
                let _ = tx.send(frame);
            },
            None,
            None,
        )
        .expect("start");
        assert!(pipeline.control().outage().is_some());
        write_tone("late", 50_000.0, rate, 8 * 4096);
        rx.recv_timeout(Duration::from_secs(10)).expect("frame");
        assert!(pipeline.control().outage().is_none());
        // Stopping must not hang, whatever state the source is in.
        drop(pipeline);
        let _ = std::fs::remove_file(path);
    }
}
