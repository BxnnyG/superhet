//! What the daemon publishes after observing a hop (`sh.v1.dev.<dev>.survey.report`).

use serde::{Deserialize, Serialize};

use crate::detect::Detection;
use crate::probe::Outcome;

/// Current wire version.
pub const VERSION: u8 = 1;

/// The two phases of a survey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Fast sweep over every hop.
    Discovery,
    /// Long dwell, rotating through the hops.
    Watch,
}

/// The tuning a report is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HopInfo {
    /// Device centre, Hz.
    pub center_hz: u64,
    /// Lower edge of the trusted span, Hz.
    pub lo_hz: u64,
    /// Upper edge of the trusted span, Hz.
    pub hi_hz: u64,
}

/// One finished observation (or one interval of a long one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Wire version.
    pub v: u8,
    /// End of the observation, Unix milliseconds.
    pub ts_ms: u64,
    /// Phase it belongs to.
    pub phase: Phase,
    /// The hop.
    pub hop: HopInfo,
    /// The last report of a long dwell that ran its full time (not cut by a yield).
    #[serde(default)]
    pub full: bool,
    /// Seconds actually observed.
    pub observed_s: f32,
    /// Frames evaluated.
    pub frames: u32,
    /// Median noise floor, dBFS.
    pub floor_db: f32,
    /// Signals found.
    pub detections: Vec<Detection>,
    /// Decoder probes that finished since the last report (identity and counts only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probes: Vec<Outcome>,
}

impl Report {
    /// Check ranges so a malformed message cannot write nonsense into the database.
    #[must_use]
    pub fn is_sane(&self) -> bool {
        self.v == VERSION
            && self.hop.lo_hz < self.hop.hi_hz
            && self.hop.hi_hz <= crate::config::MAX_HZ + 5_000_000
            && self.observed_s.is_finite()
            && (0.0..=86_400.0).contains(&self.observed_s)
            && self.floor_db.is_finite()
            && self.detections.len() <= 2_000
            && self.probes.len() <= 64
            && self.probes.iter().all(Outcome::is_sane)
            && self.detections.iter().all(|d| {
                d.freq_hz > 0
                    && d.freq_hz <= crate::config::MAX_HZ + 5_000_000
                    && d.peak_db.is_finite()
                    && d.level_db.is_finite()
                    && d.flatness_db.is_finite()
                    && d.peakiness_db.is_finite()
                    && d.burst_db.is_finite()
                    && (0.0..=1.0).contains(&d.occupancy)
            })
    }
}
