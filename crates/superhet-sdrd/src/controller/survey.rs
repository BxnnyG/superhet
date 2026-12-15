//! The band survey's hooks into the controller (`crate::survey`, ADR-0036).
//!
//! Unlike the scanner the survey holds **no lock**: a lock would turn every user into a refused
//! caller. Instead every user action (tune, VFO change, lock, profile, claim, scanner start) sets
//! a flag under the same gate the survey retunes under, so the survey either completed its
//! retune before the user's action, or sees the flag and gives way; it can never overwrite what
//! a user just set. Viewers announced by the API (`ctl.survey.presence`) and open decoder taps
//! are read by the survey thread to decide when the device is idle.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use superhet_device::TuneRequest;

use super::Controller;
use crate::control::CtlError;

/// Why the survey cannot continue with its tuning.
#[derive(Debug)]
pub enum RetuneError {
    /// A user (or a lock holder) wants the device.
    Yielded,
    /// The device refused the tuning (out of its range, ...).
    Device(CtlError),
}

/// What the survey learns when it takes the device.
pub struct SurveyBegin {
    /// Centre before the survey, Hz (restored at the end unless a user retuned).
    pub center_hz: u64,
    /// Sample rate before the survey, Hz.
    pub sample_rate: u32,
}

/// Why the device is not free for an idle-mode survey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// A lock holder (user lock, exclusive claim, scanner).
    Locked,
    /// Somebody watches or listens (announced by the API).
    Viewers,
    /// A decoder reads from the device.
    Decoder,
    /// A user acted recently.
    Cooldown,
}

impl Busy {
    /// Short name for the state document.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Viewers => "viewers",
            Self::Decoder => "decoder",
            Self::Cooldown => "cooldown",
        }
    }
}

#[derive(Default)]
pub(super) struct SurveyGate {
    active: AtomicBool,
    yielded: AtomicBool,
    user_tuned: AtomicBool,
    last_action_ms: AtomicU64,
    presence_until_ms: AtomicU64,
    view: Mutex<Option<serde_json::Value>>,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl SurveyGate {
    /// A user did something to the device (call while holding the gate).
    pub(super) fn user_action(&self, tuned: bool) {
        self.last_action_ms.store(unix_ms(), Ordering::Release);
        if self.active.load(Ordering::Acquire) {
            self.yielded.store(true, Ordering::Release);
            if tuned {
                self.user_tuned.store(true, Ordering::Release);
            }
        }
    }

    pub(super) fn view(&self) -> Option<serde_json::Value> {
        self.view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Controller {
    /// Take the device for a survey.
    ///
    /// # Errors
    /// `locked` while any lock holder exists, `invalid` when a survey already runs.
    pub fn survey_begin(&self) -> Result<SurveyBegin, CtlError> {
        let locks = self.gate();
        if locks.is_locked() {
            return Err(locks.error("surveying"));
        }
        if self.survey.active.swap(true, Ordering::AcqRel) {
            return Err(CtlError::invalid("a survey is already running"));
        }
        self.survey.yielded.store(false, Ordering::Release);
        self.survey.user_tuned.store(false, Ordering::Release);
        let state = self.control.state();
        Ok(SurveyBegin {
            center_hz: state.center_hz,
            sample_rate: state.sample_rate,
        })
    }

    /// Whether a user action asked the survey to give way since it began.
    #[must_use]
    pub fn survey_yielded(&self) -> bool {
        self.survey.yielded.load(Ordering::Acquire)
    }

    /// Move the device for the survey, unless a user got there first.
    ///
    /// # Errors
    /// [`RetuneError::Yielded`] when a user acted or a lock holder exists, otherwise the
    /// device's error.
    pub fn survey_retune(&self, center_hz: u64, sample_rate: u32) -> Result<(), RetuneError> {
        let locks = self.gate();
        if self.survey.yielded.load(Ordering::Acquire) || locks.is_locked() {
            return Err(RetuneError::Yielded);
        }
        let current = self.control.state();
        let request = TuneRequest {
            center_hz: (current.center_hz != center_hz).then_some(center_hz),
            sample_rate: (current.sample_rate != sample_rate).then_some(sample_rate),
            ..TuneRequest::default()
        };
        if request.center_hz.is_none() && request.sample_rate.is_none() {
            return Ok(());
        }
        let result = self.control.apply(&request);
        let state = result
            .as_ref()
            .map_or_else(|_| self.control.state(), Clone::clone);
        self.publish(&locks, &state);
        result
            .map(|_| ())
            .map_err(|e| RetuneError::Device(e.into()))
    }

    /// Give the device back; restores `restore` unless a user retuned meanwhile.
    pub fn survey_end(&self, restore: Option<(u64, u32)>) {
        let locks = self.gate();
        self.survey.active.store(false, Ordering::Release);
        let user_tuned = self.survey.user_tuned.load(Ordering::Acquire);
        if let Some((center_hz, sample_rate)) = restore
            && !user_tuned
            && !locks.is_locked()
        {
            let request = TuneRequest {
                center_hz: Some(center_hz),
                sample_rate: Some(sample_rate),
                ..TuneRequest::default()
            };
            if let Err(err) = self.control.apply(&request) {
                tracing::warn!(error = %err, "survey: restoring the tuning failed");
            }
        }
        self.publish(&locks, &self.control.state());
    }

    /// Record viewers announced by the API; the announcement counts for `ttl_ms`.
    pub fn survey_presence(&self, viewers: u32, ttl_ms: u64) {
        let until = if viewers > 0 { unix_ms() + ttl_ms } else { 0 };
        self.survey
            .presence_until_ms
            .store(until, Ordering::Release);
    }

    /// Why the device is not free for the survey, if it is not. `dedicated` surveys ignore
    /// viewers and decoders, but still wait out the quiet time after a user action.
    #[must_use]
    pub fn survey_busy(
        &self,
        dedicated: bool,
        decoders: usize,
        resume_after_ms: u64,
    ) -> Option<Busy> {
        if self.gate().is_locked() {
            return Some(Busy::Locked);
        }
        if !dedicated {
            if self.survey.presence_until_ms.load(Ordering::Acquire) > unix_ms() {
                return Some(Busy::Viewers);
            }
            if decoders > 0 {
                return Some(Busy::Decoder);
            }
        }
        let now = unix_ms();
        let last = self.survey.last_action_ms.load(Ordering::Acquire);
        (last > 0 && now.saturating_sub(last) < resume_after_ms).then_some(Busy::Cooldown)
    }

    /// Set the survey part of the state document and publish.
    pub fn survey_publish(&self, view: Option<serde_json::Value>) {
        *self
            .survey
            .view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = view;
        let locks = self.gate();
        self.publish(&locks, &self.control.state());
    }
}
