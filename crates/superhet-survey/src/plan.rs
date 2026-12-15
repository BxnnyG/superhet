//! Hop planning and the watch-phase scheduler.
//!
//! The survey has two phases (ADR-0036): a fast **discovery** sweep that visits every hop once
//! in frequency order, and the **watch** phase that stays minutes per hop and rotates through all
//! of them for good. The rotation picks the hop with the highest `age x (1 + boost x activity)`:
//! hops with past activity come round more often, but a quiet hop's age grows without bound, so
//! it is never starved.

use crate::config::{Config, Range};

/// Fraction of the sample rate that is trusted (the rest is filter roll-off).
pub const USABLE_FRACTION: f64 = 0.8;
/// Hop spacing as a fraction of the sample rate (neighbouring hops overlap by 20 % of it).
pub const STEP_FRACTION: f64 = 0.6;
/// Time to retune and settle per hop, seconds (for estimates).
pub const SETTLE_S: f64 = 0.5;

/// One tuning of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// Device centre, Hz.
    pub center_hz: u64,
    /// Lower edge of the trusted span, Hz.
    pub lo_hz: u64,
    /// Upper edge of the trusted span, Hz.
    pub hi_hz: u64,
    /// Long-dwell time for this hop, seconds.
    pub watch_dwell_s: u32,
    /// The hop is the first of a contiguous run (its lower edge is no continuation).
    pub run_start: bool,
}

/// What the scheduler knows about a hop.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HopState {
    /// Unix milliseconds of the last long watch, `None` = never watched.
    pub last_watched_ms: Option<u64>,
    /// Smoothed share of busy hops, 0..=1.
    pub activity: f32,
    /// Seconds of long watching so far.
    pub watched_s: f64,
}

impl HopState {
    /// Fold in a finished observation: `detections` signals were found.
    pub fn observe(&mut self, detections: usize, observed_s: f64, now_ms: u64, watch: bool) {
        let level = (detections as f32 / 5.0).min(1.0);
        self.activity = if watch || self.activity == 0.0 {
            0.7 * self.activity + 0.3 * level
        } else {
            self.activity.max(level)
        };
        if watch {
            self.watched_s += observed_s;
            self.last_watched_ms = Some(now_ms);
        }
    }
}

/// Subtract `cut` from the sorted, merged `spans`.
fn subtract(spans: Vec<(u64, u64)>, cut: &[Range]) -> Vec<(u64, u64)> {
    let mut out = spans;
    for c in cut {
        let mut next = Vec::with_capacity(out.len() + 1);
        for (a, b) in out {
            if c.end_hz <= a || c.start_hz >= b {
                next.push((a, b));
                continue;
            }
            if c.start_hz > a {
                next.push((a, c.start_hz));
            }
            if c.end_hz < b {
                next.push((c.end_hz, b));
            }
        }
        out = next;
    }
    out
}

fn merge(ranges: &[Range]) -> Vec<(u64, u64)> {
    let mut spans: Vec<(u64, u64)> = ranges.iter().map(|r| (r.start_hz, r.end_hz)).collect();
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for (a, b) in spans {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

/// The hops that cover the configured ranges (minus the exclusions), in frequency order.
#[must_use]
pub fn plan_hops(cfg: &Config) -> Vec<Hop> {
    let usable = (f64::from(cfg.sample_rate) * USABLE_FRACTION) as u64;
    let step = ((f64::from(cfg.sample_rate) * STEP_FRACTION) as u64).max(1);
    let mut hops = Vec::new();
    for (a, b) in subtract(merge(&cfg.ranges), &cfg.exclusions) {
        let mut center = a + usable / 2;
        let mut first = true;
        loop {
            let lo = center - usable / 2;
            let hi = center + usable / 2;
            hops.push(Hop {
                center_hz: center,
                lo_hz: lo,
                hi_hz: hi,
                watch_dwell_s: dwell_for(cfg, lo, hi),
                run_start: first,
            });
            first = false;
            if hi >= b {
                break;
            }
            center += step;
        }
    }
    hops
}

fn dwell_for(cfg: &Config, lo: u64, hi: u64) -> u32 {
    cfg.ranges
        .iter()
        .filter(|r| r.start_hz < hi && r.end_hz > lo)
        .filter_map(|r| r.watch_dwell_s)
        .max()
        .unwrap_or(cfg.watch_dwell_s)
}

/// Seconds one discovery sweep takes.
#[must_use]
pub fn discovery_estimate_s(hops: &[Hop], cfg: &Config) -> f64 {
    hops.len() as f64 * (f64::from(cfg.discovery_dwell_ms) / 1000.0 + SETTLE_S)
}

/// Seconds one full watch rotation takes (every hop once, before activity weighting).
#[must_use]
pub fn cycle_estimate_s(hops: &[Hop]) -> f64 {
    hops.iter()
        .map(|h| f64::from(h.watch_dwell_s) + SETTLE_S)
        .sum()
}

/// The next hop to watch, or `None` for an empty plan. Never-watched hops come first (in
/// frequency order); after that the highest `age x (1 + boost x activity)` wins.
#[must_use]
pub fn pick_watch(states: &[HopState], now_ms: u64, boost: f32) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, s) in states.iter().enumerate() {
        let score = match s.last_watched_ms {
            None => f64::INFINITY,
            Some(t) => {
                let age = now_ms.saturating_sub(t) as f64 / 1000.0 + 1.0;
                age * (1.0 + f64::from(boost) * f64::from(s.activity))
            }
        };
        if best.is_none_or(|(_, b)| score > b) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(ranges: Vec<Range>) -> Config {
        Config {
            ranges,
            ..Config::default()
        }
    }

    fn range(a: u64, b: u64, dwell: Option<u32>) -> Range {
        Range {
            start_hz: a,
            end_hz: b,
            label: None,
            watch_dwell_s: dwell,
        }
    }

    #[test]
    fn hops_cover_the_range_with_overlap() {
        let c = cfg(vec![range(100_000_000, 110_000_000, None)]);
        let hops = plan_hops(&c);
        assert!(hops.len() >= 7);
        assert_eq!(hops[0].lo_hz, 100_000_000);
        assert!(hops.last().expect("hop").hi_hz >= 110_000_000);
        for pair in hops.windows(2) {
            assert!(pair[1].lo_hz < pair[0].hi_hz, "neighbours overlap");
        }
        assert!(hops[0].run_start && !hops[1].run_start);
    }

    #[test]
    fn exclusions_remove_whole_hops_and_split_runs() {
        let mut c = cfg(vec![range(100_000_000, 130_000_000, None)]);
        c.exclusions = vec![range(110_000_000, 120_000_000, None)];
        let hops = plan_hops(&c);
        assert!(hops.iter().all(|h| h.center_hz < 110_000_000 + 960_000
            || h.center_hz > 120_000_000 - 960_000));
        assert_eq!(hops.iter().filter(|h| h.run_start).count(), 2);
    }

    #[test]
    fn the_longest_override_wins_per_hop() {
        let c = cfg(vec![
            range(100_000_000, 140_000_000, None),
            range(118_000_000, 137_000_000, Some(300)),
        ]);
        let hops = plan_hops(&c);
        let air = hops
            .iter()
            .find(|h| h.lo_hz <= 125_000_000 && h.hi_hz >= 125_000_000)
            .expect("hop");
        assert_eq!(air.watch_dwell_s, 300);
        assert_eq!(hops[0].watch_dwell_s, c.watch_dwell_s);
        assert!(cycle_estimate_s(&hops) > hops.len() as f64 * f64::from(c.watch_dwell_s));
    }

    #[test]
    fn rotation_visits_everything_first_and_never_starves_quiet_hops() {
        let n = 20;
        let mut states = vec![HopState::default(); n];
        let mut now = 1_000_000u64;
        let mut order = Vec::new();
        for _ in 0..n {
            let i = pick_watch(&states, now, 3.0).expect("pick");
            order.push(i);
            states[i].observe(0, 180.0, now, true);
            now += 180_000;
        }
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..n).collect::<Vec<_>>(), "first cycle covers all");
        // Hop 3 is very active, everything else quiet: it comes round more often, yet every
        // quiet hop is watched again within a bounded time.
        states[3].activity = 1.0;
        let mut visits = vec![0u32; n];
        let mut longest_gap = vec![0u64; n];
        let mut last = vec![now; n];
        for _ in 0..400 {
            let i = pick_watch(&states, now, 3.0).expect("pick");
            visits[i] += 1;
            longest_gap[i] = longest_gap[i].max(now - last[i]);
            last[i] = now;
            states[i].observe(if i == 3 { 5 } else { 0 }, 180.0, now, true);
            now += 180_000;
        }
        assert!(visits[3] > 2 * visits[0], "active hop gets more looks");
        assert!(visits.iter().all(|&v| v >= 5), "no hop starves: {visits:?}");
    }
}
