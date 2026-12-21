//! When the survey may run. The worker evaluates this once a minute per device.

use serde::{Deserialize, Serialize};

/// The schedule of one device's survey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Schedule {
    /// Whenever the device is free (and, in idle mode, quiet).
    #[default]
    Continuous,
    /// Only between two local hours; the window may wrap midnight (`22` to `6`).
    Nightly {
        /// First hour of the window, 0-23.
        start_hour: u8,
        /// Hour the window ends, 0-23 (exclusive).
        end_hour: u8,
        /// Local time minus UTC, minutes (the daemon has no time zone database).
        utc_offset_min: i32,
    },
    /// Only started and stopped by hand.
    Manual,
}

impl Schedule {
    /// Check the hours and the offset.
    ///
    /// # Errors
    /// A message naming the bad field.
    pub fn validate(&self) -> Result<(), String> {
        if let Self::Nightly {
            start_hour,
            end_hour,
            utc_offset_min,
        } = *self
        {
            if start_hour > 23 || end_hour > 23 {
                return Err("schedule hours must be 0..=23".into());
            }
            if start_hour == end_hour {
                return Err("schedule start and end hour must differ".into());
            }
            if !(-14 * 60..=14 * 60).contains(&utc_offset_min) {
                return Err("utc_offset_min must be within +-14 h".into());
            }
        }
        Ok(())
    }

    /// Whether the worker should have the survey running at `unix_s`. `Manual` is never "due":
    /// nothing starts or stops it automatically.
    #[must_use]
    pub fn due(&self, unix_s: i64) -> Option<bool> {
        match *self {
            Self::Continuous => Some(true),
            Self::Manual => None,
            Self::Nightly {
                start_hour,
                end_hour,
                utc_offset_min,
            } => {
                let local = unix_s + i64::from(utc_offset_min) * 60;
                let hour = u8::try_from(local.rem_euclid(86_400) / 3_600).unwrap_or(0);
                Some(if start_hour < end_hour {
                    (start_hour..end_hour).contains(&hour)
                } else {
                    hour >= start_hour || hour < end_hour
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightly_window_wraps_midnight_and_follows_the_offset() {
        let s = Schedule::Nightly {
            start_hour: 22,
            end_hour: 6,
            utc_offset_min: 60,
        };
        // 2026-01-01 00:00 UTC is 01:00 local.
        let midnight = 1_767_225_600;
        assert_eq!(s.due(midnight), Some(true));
        assert_eq!(s.due(midnight + 6 * 3600), Some(false)); // 07:00 local
        assert_eq!(s.due(midnight + 21 * 3600), Some(true)); // 22:00 local
        assert_eq!(s.due(midnight + 20 * 3600), Some(false)); // 21:00 local
        assert_eq!(Schedule::Manual.due(0), None);
        assert_eq!(Schedule::Continuous.due(0), Some(true));
    }

    #[test]
    fn bad_schedules_are_refused() {
        let bad = Schedule::Nightly {
            start_hour: 3,
            end_hour: 3,
            utc_offset_min: 0,
        };
        assert!(bad.validate().is_err());
        assert!(Schedule::Continuous.validate().is_ok());
    }
}
