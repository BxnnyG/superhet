//! Survey configuration: what is swept, how long each hop is watched, when the survey may run.

use serde::{Deserialize, Serialize};

use crate::schedule::Schedule;

/// Lowest frequency a range may start at, Hz.
pub const MIN_HZ: u64 = 100_000;
/// Highest frequency a range may end at, Hz.
pub const MAX_HZ: u64 = 6_000_000_000;
/// Most ranges (and exclusions) a configuration may carry.
pub const MAX_RANGES: usize = 64;

/// A frequency range, optionally with its own long-dwell time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    /// Lower edge, Hz.
    pub start_hz: u64,
    /// Upper edge, Hz.
    pub end_hz: u64,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Long-dwell time per hop for hops that touch this range, seconds (ranges only; ignored for
    /// exclusions). The longest override among the ranges a hop touches wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_dwell_s: Option<u32>,
}

impl Range {
    fn new(label: &str, start_mhz: f64, end_mhz: f64, watch_dwell_s: Option<u32>) -> Self {
        Self {
            start_hz: (start_mhz * 1e6).round() as u64,
            end_hz: (end_mhz * 1e6).round() as u64,
            label: Some(label.to_owned()),
            watch_dwell_s,
        }
    }

    /// Whether `hz` lies inside.
    #[must_use]
    pub fn contains(&self, hz: u64) -> bool {
        (self.start_hz..self.end_hz).contains(&hz)
    }
}

/// Who may share the device with the survey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Only while nobody uses the device (no viewers, no decoders, no lock, quiet for
    /// `resume_after_s`).
    #[default]
    Idle,
    /// The device is reserved for surveys: viewers and decoders do not hold it back. A tuning
    /// lock, an exclusive claim or a user retune still makes the survey yield.
    Dedicated,
}

/// What the daemon runs: ranges, dwell times and detection parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Ranges to sweep (their union).
    pub ranges: Vec<Range>,
    /// Ranges never reported (and, when they cover whole hops, never visited).
    pub exclusions: Vec<Range>,
    /// Sample rate of the sweep, Hz.
    pub sample_rate: u32,
    /// Phase 1: time per hop of the fast discovery sweep, milliseconds.
    pub discovery_dwell_ms: u32,
    /// Phase 2: default long-dwell time per hop, seconds (ranges can override it).
    pub watch_dwell_s: u32,
    /// Level above the per-frame noise floor that counts as a signal, dB.
    pub threshold_db: f32,
    /// Frames a bin has to be above the threshold in one observation to count.
    pub min_hits: u32,
    /// Who may share the device.
    pub mode: Mode,
    /// Quiet time after the last user action before an idle-mode survey resumes, seconds.
    pub resume_after_s: u32,
    /// How much more often hops with past activity are watched (0 = round robin only).
    pub activity_boost: f32,
    /// Long dwells report their findings at this interval, seconds.
    pub report_every_s: u32,
    /// Confirm protocols with short decoder probes during long dwells (ADR-0036).
    pub probes: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ranges: vec![
                Range::new("R820T tuning range", 24.0, 1766.0, None),
                // Known active segments get longer looks (Germany; `docs/band-survey.md`).
                Range::new("Airband AM", 118.0, 137.0, Some(300)),
                Range::new("APRS / 2 m", 144.0, 146.0, Some(300)),
                Range::new("Marine VHF / AIS", 156.0, 163.0, Some(300)),
                Range::new("TETRA 380-400", 380.0, 400.0, Some(300)),
                Range::new("TETRA 410-430", 410.0, 430.0, Some(300)),
                Range::new("PMR446 / LPD433", 433.0, 447.0, Some(300)),
                Range::new("Paging 465-467", 465.0, 467.0, Some(300)),
            ],
            exclusions: Vec::new(),
            sample_rate: 2_400_000,
            discovery_dwell_ms: 2_000,
            watch_dwell_s: 180,
            threshold_db: 8.0,
            min_hits: 2,
            mode: Mode::Idle,
            resume_after_s: 120,
            activity_boost: 3.0,
            report_every_s: 60,
            probes: true,
        }
    }
}

impl Config {
    /// Check ranges and numbers.
    ///
    /// # Errors
    /// A message naming the first bad field.
    pub fn validate(&self) -> Result<(), String> {
        if self.ranges.is_empty() || self.ranges.len() > MAX_RANGES {
            return Err(format!("ranges must hold 1..={MAX_RANGES} entries"));
        }
        if self.exclusions.len() > MAX_RANGES {
            return Err(format!("at most {MAX_RANGES} exclusions"));
        }
        for r in self.ranges.iter().chain(&self.exclusions) {
            if r.start_hz < MIN_HZ || r.end_hz > MAX_HZ || r.start_hz >= r.end_hz {
                return Err(format!(
                    "range {}..{} Hz is invalid (allowed {MIN_HZ}..{MAX_HZ}, start < end)",
                    r.start_hz, r.end_hz
                ));
            }
            if r.label.as_ref().is_some_and(|l| l.chars().count() > 64) {
                return Err("range label is longer than 64 characters".into());
            }
            if r.watch_dwell_s.is_some_and(|d| !(10..=86_400).contains(&d)) {
                return Err("range watch_dwell_s must be 10..=86400".into());
            }
        }
        if !(1_000_000..=3_200_000).contains(&self.sample_rate) {
            return Err("sample_rate must be 1000000..=3200000".into());
        }
        if !(500..=60_000).contains(&self.discovery_dwell_ms) {
            return Err("discovery_dwell_ms must be 500..=60000".into());
        }
        if !(10..=86_400).contains(&self.watch_dwell_s) {
            return Err("watch_dwell_s must be 10..=86400".into());
        }
        if !(3.0..=40.0).contains(&self.threshold_db) {
            return Err("threshold_db must be 3..=40".into());
        }
        if !(1..=1000).contains(&self.min_hits) {
            return Err("min_hits must be 1..=1000".into());
        }
        if self.resume_after_s > 86_400 {
            return Err("resume_after_s must be at most 86400".into());
        }
        if !(0.0..=20.0).contains(&self.activity_boost) {
            return Err("activity_boost must be 0..=20".into());
        }
        if !(5..=3600).contains(&self.report_every_s) {
            return Err("report_every_s must be 5..=3600".into());
        }
        Ok(())
    }
}

/// What the admin saves per device: the switch, the schedule and the sweep configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// Whether the worker starts the survey when the schedule allows it.
    pub enabled: bool,
    /// When it may run.
    pub schedule: Schedule,
    /// What it does.
    pub config: Config,
    /// A Start by hand outside the windows of a timed schedule: the survey runs until this time
    /// (unix seconds). Set by the API, never by the client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_until: Option<i64>,
}

/// How long a Start by hand outside the schedule runs.
pub const OVERRIDE_S: i64 = 3_600;

impl Settings {
    /// Whether the survey should run at `unix_s` (`None`: a manual schedule, hands off).
    /// `zone_offset_min` is the current offset of the schedule's time zone, if resolved.
    #[must_use]
    pub fn due(&self, unix_s: i64, zone_offset_min: Option<i32>) -> Option<bool> {
        if !self.enabled {
            return Some(false);
        }
        if self.schedule.is_timed() && self.override_until.is_some_and(|until| unix_s < until) {
            return Some(true);
        }
        self.schedule.due_at(unix_s, zone_offset_min)
    }

    /// Note a Start by hand at `unix_s`: outside the windows of a timed schedule it becomes an
    /// override of [`OVERRIDE_S`], otherwise there is nothing to override.
    pub fn start_by_hand(&mut self, unix_s: i64, zone_offset_min: Option<i32>) {
        let outside = self.schedule.is_timed()
            && self.schedule.due_at(unix_s, zone_offset_min) == Some(false);
        self.override_until = outside.then_some(unix_s + OVERRIDE_S);
    }

    /// Check the schedule and the configuration.
    ///
    /// # Errors
    /// A message naming the first bad field.
    pub fn validate(&self) -> Result<(), String> {
        self.schedule.validate()?;
        self.config.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_valid_and_round_trips() {
        let c = Config::default();
        c.validate().expect("default is valid");
        let text = serde_json::to_string(&c).expect("json");
        assert_eq!(serde_json::from_str::<Config>(&text).expect("back"), c);
    }

    #[test]
    fn bad_values_are_refused() {
        let mut c = Config::default();
        c.ranges[0].end_hz = c.ranges[0].start_hz;
        assert!(c.validate().is_err());
        let c = Config {
            watch_dwell_s: 1,
            ..Config::default()
        };
        assert!(c.validate().is_err());
        let mut c = Config::default();
        c.ranges.clear();
        assert!(c.validate().is_err());
        assert!(serde_json::from_str::<Config>(r#"{"nope":1}"#).is_err());
    }

    #[test]
    fn a_start_outside_the_window_is_a_bounded_override() {
        let mut s = Settings {
            enabled: true,
            schedule: Schedule::Nightly {
                start_hour: 1,
                end_hour: 2,
                utc_offset_min: 0,
                time_zone: None,
            },
            ..Settings::default()
        };
        let noon = 12 * 3600;
        assert_eq!(s.due(noon, None), Some(false));
        s.start_by_hand(noon, None);
        assert_eq!(s.override_until, Some(noon + OVERRIDE_S));
        assert_eq!(s.due(noon + 60, None), Some(true));
        assert_eq!(s.due(noon + OVERRIDE_S, None), Some(false));
        s.start_by_hand(3600, None); // inside the window: no override
        assert_eq!(s.override_until, None);
    }
}
