//! Gaps in a recording: wall-clock time for which no samples arrived. The file holds only what
//! was received, so the metadata says where time is missing and how much.

use serde_json::{Value, json};

/// A hole shorter than this is timing jitter, not a gap.
pub const MIN_GAP_MS: u64 = 1000;
/// Most gaps listed per recording; further ones only add to the total.
const MAX_GAPS: usize = 500;

/// One hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    /// Position in the recorded data at which time is missing, milliseconds.
    pub at_ms: u64,
    /// Wall-clock start of the hole, Unix milliseconds.
    pub unix_ms: u64,
    /// Missing time, milliseconds.
    pub length_ms: u64,
}

/// Follows the wall-clock times of the received data.
#[derive(Debug, Default)]
pub struct GapTracker {
    /// When the next data should start; `None` before anything was seen.
    expected_ms: Option<u64>,
    gaps: Vec<Gap>,
    total_ms: u64,
}

impl GapTracker {
    /// A tracker for a recording that started at `start_ms`: data missing from the beginning
    /// is a gap too.
    #[must_use]
    pub fn from_start(start_ms: u64) -> Self {
        Self {
            expected_ms: Some(start_ms),
            ..Self::default()
        }
    }

    fn add(&mut self, at_ms: u64, unix_ms: u64, length_ms: u64) {
        self.total_ms = self.total_ms.saturating_add(length_ms);
        if self.gaps.len() < MAX_GAPS {
            self.gaps.push(Gap {
                at_ms,
                unix_ms,
                length_ms,
            });
        }
    }

    /// Data covering `duration_ms` from `start_ms` arrives; `at_ms` is where it goes.
    pub fn observe(&mut self, start_ms: u64, duration_ms: u64, at_ms: u64) {
        if let Some(expected) = self.expected_ms {
            let missing = start_ms.saturating_sub(expected);
            if missing >= MIN_GAP_MS {
                self.add(at_ms, expected, missing);
            }
        }
        self.expected_ms = Some(start_ms.saturating_add(duration_ms));
    }

    /// The recording ends after `silent_ms` without data, holding `at_ms` of it.
    pub fn finish(&mut self, silent_ms: u64, at_ms: u64) {
        if let Some(expected) = self.expected_ms.take()
            && silent_ms >= MIN_GAP_MS
        {
            self.add(at_ms, expected, silent_ms);
        }
    }

    /// Whether nothing has been observed yet.
    #[must_use]
    pub fn is_unused(&self) -> bool {
        self.expected_ms.is_none() && self.gaps.is_empty()
    }

    /// The gaps so far.
    #[must_use]
    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }

    /// Add `gaps` (and `gap_ms`, the total) to the metadata of a recording that has any.
    pub fn write_to(&self, meta: &mut Value) {
        if self.gaps.is_empty() {
            return;
        }
        meta["gaps"] = self
            .gaps
            .iter()
            .map(|g| json!({"at_ms": g.at_ms, "unix_ms": g.unix_ms, "length_ms": g.length_ms}))
            .collect();
        meta["gap_ms"] = json!(self.total_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holes_are_recorded_with_position_and_length() {
        let mut t = GapTracker::from_start(10_000);
        t.observe(10_100, 20, 0);
        t.observe(10_120, 20, 20);
        // 18 s without data.
        t.observe(28_140, 20, 40);
        t.observe(28_600, 20, 60);
        t.finish(2_380, 80);
        assert_eq!(
            t.gaps(),
            [
                Gap {
                    at_ms: 40,
                    unix_ms: 10_140,
                    length_ms: 18_000
                },
                Gap {
                    at_ms: 80,
                    unix_ms: 28_620,
                    length_ms: 2_380
                }
            ]
        );
        let mut meta = json!({});
        t.write_to(&mut meta);
        assert_eq!(meta["gap_ms"], 20_380);
        assert_eq!(meta["gaps"][0]["length_ms"], 18_000);
    }

    #[test]
    fn a_continuous_recording_has_none() {
        let mut t = GapTracker::default();
        for i in 0..100u64 {
            t.observe(5_000 + i * 20 + (i % 3), 20, i * 20);
        }
        t.finish(300, 2_000);
        let mut meta = json!({});
        t.write_to(&mut meta);
        assert_eq!(meta, json!({}));
    }
}
