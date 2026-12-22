//! When the survey may run. The worker evaluates this once a minute per device.

use serde::{Deserialize, Serialize};

/// Most windows in a [`Schedule::Windows`].
pub const MAX_WINDOWS: usize = 14;

/// All seven weekdays in [`Window::days`].
pub const ALL_DAYS: u8 = 0b0111_1111;

/// One time window of a weekly schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    /// Weekdays the window *starts* on, bit 0 = Monday ... bit 6 = Sunday.
    pub days: u8,
    /// Start, minutes after local midnight (0..1440).
    pub start_min: u16,
    /// End (exclusive), minutes after local midnight (0..=1440). An end at or before the start
    /// runs past midnight into the next day.
    pub end_min: u16,
}

impl Window {
    /// Whether local time `weekday` (0 = Monday) at `minute` of the day is inside the window.
    fn contains(&self, weekday: u8, minute: u16) -> bool {
        let starts_on = |day: u8| self.days & (1 << day) != 0;
        if self.start_min < self.end_min {
            starts_on(weekday) && (self.start_min..self.end_min).contains(&minute)
        } else {
            // Wraps midnight: the evening part belongs to the day it started on, the morning
            // part to the day before.
            (starts_on(weekday) && minute >= self.start_min)
                || (starts_on((weekday + 6) % 7) && minute < self.end_min)
        }
    }
}

/// The schedule of one device's survey.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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
    /// Only inside weekly time windows (several per day or per weekday are fine).
    Windows {
        /// The windows; the survey runs while any of them is open.
        windows: Vec<Window>,
        /// Local time minus UTC, minutes.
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
        if let Self::Windows {
            windows,
            utc_offset_min,
        } = self
        {
            if windows.is_empty() || windows.len() > MAX_WINDOWS {
                return Err(format!("schedule needs 1..={MAX_WINDOWS} windows"));
            }
            if !(-14 * 60..=14 * 60).contains(utc_offset_min) {
                return Err("utc_offset_min must be within +-14 h".into());
            }
            for w in windows {
                if w.days == 0 || w.days & !ALL_DAYS != 0 {
                    return Err("a window needs at least one weekday (bits 0..=6)".into());
                }
                if w.start_min >= 1440 || w.end_min > 1440 || w.start_min == w.end_min {
                    return Err("window times must be 0..1440 minutes and differ".into());
                }
            }
        }
        Ok(())
    }

    /// Whether the worker should have the survey running at `unix_s`. `Manual` is never "due":
    /// nothing starts or stops it automatically.
    #[must_use]
    pub fn due(&self, unix_s: i64) -> Option<bool> {
        match self {
            Self::Continuous => Some(true),
            Self::Manual => None,
            Self::Windows {
                windows,
                utc_offset_min,
            } => {
                let local = unix_s + i64::from(*utc_offset_min) * 60;
                // 1970-01-01 was a Thursday (3 with Monday = 0).
                let weekday =
                    u8::try_from((local.div_euclid(86_400) + 3).rem_euclid(7)).unwrap_or(0);
                let minute = u16::try_from(local.rem_euclid(86_400) / 60).unwrap_or(0);
                Some(windows.iter().any(|w| w.contains(weekday, minute)))
            }
            Self::Nightly {
                start_hour,
                end_hour,
                utc_offset_min,
            } => {
                let local = unix_s + i64::from(*utc_offset_min) * 60;
                let hour = u8::try_from(local.rem_euclid(86_400) / 3_600).unwrap_or(0);
                Some(if start_hour < end_hour {
                    (*start_hour..*end_hour).contains(&hour)
                } else {
                    hour >= *start_hour || hour < *end_hour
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
    fn weekly_windows_follow_the_weekday_and_wrap_midnight() {
        // 2026-01-05 is a Monday; 00:00 UTC.
        let monday = 1_767_571_200;
        let s = Schedule::Windows {
            windows: vec![
                // Friday 22:00 to Saturday 06:00.
                Window {
                    days: 1 << 4,
                    start_min: 22 * 60,
                    end_min: 6 * 60,
                },
                // Weekdays 12:00 to 13:30.
                Window {
                    days: 0b0001_1111,
                    start_min: 12 * 60,
                    end_min: 13 * 60 + 30,
                },
            ],
            utc_offset_min: 0,
        };
        assert!(s.validate().is_ok());
        assert_eq!(s.due(monday + 12 * 3600 + 60), Some(true));
        assert_eq!(s.due(monday + 13 * 3600 + 30 * 60), Some(false));
        let friday = monday + 4 * 86_400;
        assert_eq!(s.due(friday + 23 * 3600), Some(true));
        assert_eq!(s.due(friday + 86_400 + 5 * 3600), Some(true)); // Saturday 05:00
        assert_eq!(s.due(friday + 86_400 + 7 * 3600), Some(false));
        assert_eq!(s.due(monday + 5 * 3600), Some(false)); // Monday morning: Sunday has none
        // Saturday noon: the weekday window does not run at the weekend.
        assert_eq!(s.due(friday + 86_400 + 12 * 3600 + 60), Some(false));
        // The offset moves the day: UTC Monday 23:30 is Tuesday 01:30 at +2.
        let shifted = Schedule::Windows {
            windows: vec![Window {
                days: 1 << 1,
                start_min: 60,
                end_min: 120,
            }],
            utc_offset_min: 120,
        };
        assert_eq!(shifted.due(monday + 23 * 3600 + 30 * 60), Some(true));
    }

    #[test]
    fn bad_windows_are_refused() {
        let w = |days, start_min, end_min| Schedule::Windows {
            windows: vec![Window {
                days,
                start_min,
                end_min,
            }],
            utc_offset_min: 0,
        };
        assert!(w(1, 0, 60).validate().is_ok());
        assert!(w(0, 0, 60).validate().is_err());
        assert!(w(0x80, 0, 60).validate().is_err());
        assert!(w(1, 60, 60).validate().is_err());
        assert!(w(1, 1440, 60).validate().is_err());
        assert!(w(1, 0, 1441).validate().is_err());
        let empty = Schedule::Windows {
            windows: Vec::new(),
            utc_offset_min: 0,
        };
        assert!(empty.validate().is_err());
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
