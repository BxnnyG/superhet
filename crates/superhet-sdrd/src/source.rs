//! The device behind a stable control handle: the daemon keeps its tuning, VFOs and decoders
//! while the sample stream is missing and the source is reopened (ADR-0042).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use superhet_device::{
    Device, DeviceControl, DeviceState, Error, Outage, TuneRequest, open_from_spec,
    placeholder_state,
};

/// Opens a fresh instance of the source.
pub type Opener = Box<dyn FnMut() -> Result<Box<dyn Device>, Error> + Send>;

/// When a stream counts as lost and how fast it is retried.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Silence after which a stream that did not close counts as lost.
    pub stall: Duration,
    /// Pause before the first attempt to reopen.
    pub backoff_min: Duration,
    /// Longest pause between attempts.
    pub backoff_max: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            stall: Duration::from_secs(3),
            backoff_min: Duration::from_millis(500),
            backoff_max: Duration::from_secs(10),
        }
    }
}

/// Everything the pipeline needs to stream from a source and to get it back.
pub struct Source {
    /// The open device; `None` if it was missing at start-up.
    pub device: Option<Box<dyn Device>>,
    /// The control handle shared with the rest of the daemon.
    pub control: Arc<SourceControl>,
    /// Reopens the source.
    pub open: Opener,
    /// Loss detection and retry pacing.
    pub timing: Timing,
}

impl Source {
    /// Open the source described by `spec`. A missing or busy device is not an error: the
    /// daemon starts without samples and keeps trying.
    ///
    /// # Errors
    /// Only for a specification that can never work.
    pub fn from_spec(spec: &str) -> Result<Self, Error> {
        let placeholder = placeholder_state(spec)?;
        let spec = spec.to_owned();
        Self::new(Box::new(move || open_from_spec(&spec)), placeholder)
    }

    /// Like [`Source::from_spec`] with a custom opener.
    ///
    /// # Errors
    /// [`Error::Config`] from the first attempt to open.
    pub fn new(mut open: Opener, placeholder: DeviceState) -> Result<Self, Error> {
        let (device, control) = match open() {
            Ok(device) => {
                let control = SourceControl::new(device.control().state());
                control.lock().live = Some(device.control());
                (Some(device), control)
            }
            Err(err @ Error::Config(_)) => return Err(err),
            Err(err) => {
                tracing::error!(error = %err, "no signal from the receiver; retrying");
                let control = SourceControl::new(placeholder);
                control.lost(&err.to_string());
                (None, control)
            }
        };
        Ok(Self {
            device,
            control: Arc::new(control),
            open,
            timing: Timing::default(),
        })
    }
}

struct Inner {
    /// Control of the open device; `None` while it is missing.
    live: Option<Arc<dyn DeviceControl>>,
    /// Settings the device runs with, or has to get back. Epoch without `epoch_base`.
    last: DeviceState,
    outage: Option<Outage>,
}

/// [`DeviceControl`] that survives the device: while the source is missing it answers with the
/// last settings and remembers changes, which are applied to the next device.
pub struct SourceControl {
    inner: Mutex<Inner>,
    /// Added to the epochs of the current device, so a new device never repeats an old one.
    epoch_base: AtomicU64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Apply the settings of `want` one by one, so one that is refused does not stop the others.
fn restore(control: &dyn DeviceControl, want: &DeviceState) {
    let none = TuneRequest::default();
    let steps = [
        TuneRequest {
            sample_rate: Some(want.sample_rate),
            ..none
        },
        TuneRequest {
            center_hz: Some(want.center_hz),
            ..none
        },
        TuneRequest {
            gain: want.gain,
            ..none
        },
        TuneRequest {
            ppm: (want.ppm != 0).then_some(want.ppm),
            ..none
        },
        TuneRequest {
            bias_tee: want.bias_tee.then_some(true),
            ..none
        },
    ];
    for request in steps.iter().filter(|r| !r.is_empty()) {
        if let Err(err) = control.apply(request) {
            tracing::warn!(error = %err, ?request, "could not restore a device setting");
        }
    }
}

impl SourceControl {
    fn new(last: DeviceState) -> Self {
        Self {
            inner: Mutex::new(Inner {
                live: None,
                last,
                outage: None,
            }),
            epoch_base: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offset for the tuning epochs of blocks of the current device.
    pub fn epoch_base(&self) -> u64 {
        self.epoch_base.load(Ordering::Acquire)
    }

    fn shifted(&self, mut state: DeviceState) -> DeviceState {
        state.tuning_epoch += self.epoch_base();
        state
    }

    /// The stream is gone (or could not be reopened).
    pub fn lost(&self, reason: &str) {
        let live = self.lock().live.take();
        // Outside the lock: a backend may block on its own lock.
        let state = live.map(|c| c.state());
        let mut inner = self.lock();
        if let Some(state) = state {
            let epoch = state.tuning_epoch + self.epoch_base();
            self.epoch_base.store(epoch + 1, Ordering::Release);
            inner.last = DeviceState {
                tuning_epoch: 0,
                ..state
            };
        }
        match &mut inner.outage {
            Some(outage) => reason.clone_into(&mut outage.last_error),
            None => {
                inner.outage = Some(Outage {
                    since_ms: now_ms(),
                    attempts: 0,
                    last_error: reason.to_owned(),
                });
            }
        }
    }

    /// One more attempt to reopen is being made.
    pub fn attempt(&self) {
        if let Some(outage) = &mut self.lock().outage {
            outage.attempts = outage.attempts.saturating_add(1);
        }
    }

    /// A new device is open: give it the settings and make it the live one.
    pub fn attach(&self, control: Arc<dyn DeviceControl>) {
        loop {
            let want = self.lock().last.clone();
            restore(control.as_ref(), &want);
            let mut inner = self.lock();
            // A tune request may have arrived meanwhile.
            if inner.last == want {
                inner.live = Some(control);
                return;
            }
        }
    }

    /// Samples arrive again. Returns the outage that ended.
    pub fn delivering(&self) -> Option<Outage> {
        self.lock().outage.take()
    }
}

impl DeviceControl for SourceControl {
    fn state(&self) -> DeviceState {
        let live = self.lock().live.clone();
        match live {
            Some(control) => self.shifted(control.state()),
            None => {
                let last = self.lock().last.clone();
                self.shifted(last)
            }
        }
    }

    fn apply(&self, request: &TuneRequest) -> Result<DeviceState, Error> {
        let live = self.lock().live.clone();
        if let Some(control) = live {
            let state = control.apply(request)?;
            self.lock().last = DeviceState {
                tuning_epoch: 0,
                ..state.clone()
            };
            return Ok(self.shifted(state));
        }
        let mut inner = self.lock();
        let mut next = inner.last.clone();
        if next.driver == "file"
            && (request.sample_rate.is_some_and(|r| r != next.sample_rate)
                || request.gain.is_some()
                || request.ppm.is_some_and(|p| p != 0)
                || request.bias_tee == Some(true))
        {
            return Err(Error::Unsupported("file replay only changes its centre"));
        }
        next.center_hz = request.center_hz.unwrap_or(next.center_hz);
        next.sample_rate = request.sample_rate.unwrap_or(next.sample_rate);
        next.gain = request.gain.or(next.gain);
        next.ppm = request.ppm.unwrap_or(next.ppm);
        next.bias_tee = request.bias_tee.unwrap_or(next.bias_tee);
        if next != inner.last {
            self.epoch_base.fetch_add(1, Ordering::AcqRel);
            inner.last = next.clone();
        }
        Ok(self.shifted(next))
    }

    fn outage(&self) -> Option<Outage> {
        self.lock().outage.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing() -> Opener {
        Box::new(|| {
            Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no stick",
            )))
        })
    }

    fn placeholder() -> DeviceState {
        placeholder_state("rtlsdr:0?freq=100000000&rate=2048000").expect("spec")
    }

    #[test]
    fn a_missing_device_starts_in_an_outage_and_remembers_tuning() {
        let source = Source::new(missing(), placeholder()).expect("starts without the stick");
        assert!(source.device.is_none());
        let outage = source.control.outage().expect("outage");
        assert_eq!(outage.attempts, 0);
        assert!(outage.last_error.contains("no stick"));
        let state = source
            .control
            .apply(&TuneRequest {
                center_hz: Some(145_500_000),
                ..TuneRequest::default()
            })
            .expect("remembered");
        assert_eq!((state.center_hz, state.tuning_epoch), (145_500_000, 1));
        assert_eq!(source.control.state().center_hz, 145_500_000);
    }

    #[test]
    fn a_broken_specification_still_fails_start_up() {
        assert!(matches!(
            Source::from_spec("nonsense:0").map(|_| ()),
            Err(Error::Config(_))
        ));
    }
}
