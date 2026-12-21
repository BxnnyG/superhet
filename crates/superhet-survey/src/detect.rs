//! Detection on the spectrum frames of one hop.
//!
//! The daemon feeds every frame (dBFS per bin) of a hop into an [`Accumulator`]. Per frame a
//! noise floor is estimated from the lower percentile of the usable bins, so a fading band or a
//! drifting gain does not move the threshold away. A bin counts as "hit" in a frame when it
//! exceeds that frame's floor by the threshold. After the dwell [`Accumulator::finish`] turns
//! the hits into signals: contiguous hit bins become one detection with centre, bandwidth
//! (extent within 26 dB of the peak), level, occupancy (share of frames the strongest bin was
//! above the threshold), burstiness (max-hold over mean) and shape numbers for the classifier.
//!
//! The centre of the hop (DC spike of the RTL-SDR) is masked, and a signal that touches the edge
//! of the trusted span is flagged `clipped` (its other half is in the neighbouring hop).

use serde::{Deserialize, Serialize};

use crate::config::Range;
use crate::plan::USABLE_FRACTION;

/// Hz around the hop centre that are not evaluated (DC spike).
pub const DC_MASK_HZ: f64 = 10_000.0;
/// Percentile of the usable bins that estimates the noise floor.
const FLOOR_PERCENTILE: f64 = 0.20;
/// Bins of gap that still join two hit regions.
const GAP_BINS: usize = 2;
/// dB below the peak that still counts to the bandwidth.
const BW_DROP_DB: f32 = 26.0;
/// dB below the peak that counts to the flatness measure.
const CORE_DROP_DB: f32 = 10.0;

/// One signal found in a hop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Detection {
    /// Centre of gravity, Hz.
    pub freq_hz: u64,
    /// Occupied bandwidth (within 26 dB of the peak), Hz.
    pub bw_hz: u32,
    /// Lower edge, Hz.
    pub lo_hz: u64,
    /// Upper edge, Hz.
    pub hi_hz: u64,
    /// Highest level seen (max hold), dBFS.
    pub peak_db: f32,
    /// Mean level of the strongest bin over the observation, dBFS.
    pub level_db: f32,
    /// Share of the frames in which the signal was above the threshold, 0..=1.
    pub occupancy: f32,
    /// Standard deviation of the level within 10 dB of the peak, dB (0 for narrow signals).
    pub flatness_db: f32,
    /// Peak minus mean level over the bandwidth, dB.
    pub peakiness_db: f32,
    /// Max hold minus mean at the peak bin, dB (high = bursty).
    pub burst_db: f32,
    /// The signal touches the edge of the trusted span.
    pub clipped: bool,
}

/// What one observation of a hop found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HopResult {
    /// Median noise floor over the frames, dBFS.
    pub floor_db: f32,
    /// Frames evaluated.
    pub frames: u32,
    /// Signals, lowest frequency first.
    pub detections: Vec<Detection>,
}

/// Collects the frames of one observation.
pub struct Accumulator {
    center_hz: u64,
    rate: u32,
    threshold_db: f32,
    sum_pow: Vec<f64>,
    max_db: Vec<f32>,
    hits: Vec<u32>,
    floors: Vec<f32>,
    frames: u32,
    usable: std::ops::RangeInclusive<usize>,
    dc: std::ops::RangeInclusive<usize>,
    scratch: Vec<f32>,
}

impl Accumulator {
    /// A new observation of a frame layout of `bins` bins at `center_hz` / `rate`.
    #[must_use]
    pub fn new(center_hz: u64, rate: u32, bins: usize, threshold_db: f32) -> Self {
        let n = bins.max(1);
        let bin_hz = f64::from(rate) / n as f64;
        let index = |off_hz: f64| ((off_hz + f64::from(rate) / 2.0) / bin_hz - 0.5).round();
        let half = f64::from(rate) * USABLE_FRACTION / 2.0;
        let lo = index(-half).max(0.0) as usize;
        let hi = (index(half).max(0.0) as usize).min(n - 1);
        let dc_lo = index(-DC_MASK_HZ).max(0.0) as usize;
        let dc_hi = (index(DC_MASK_HZ).max(0.0) as usize).min(n - 1);
        Self {
            center_hz,
            rate,
            threshold_db,
            sum_pow: vec![0.0; n],
            max_db: vec![f32::NEG_INFINITY; n],
            hits: vec![0; n],
            floors: Vec::new(),
            frames: 0,
            usable: lo..=hi,
            dc: dc_lo..=dc_hi,
            scratch: Vec::new(),
        }
    }

    /// Frames taken so far.
    #[must_use]
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Add a frame; `false` (and nothing added) when its size does not match.
    pub fn push(&mut self, db: &[f32]) -> bool {
        if db.len() != self.sum_pow.len() {
            return false;
        }
        self.scratch.clear();
        self.scratch.extend(
            self.usable
                .clone()
                .filter(|i| !self.dc.contains(i))
                .map(|i| db[i]),
        );
        if self.scratch.is_empty() {
            return false;
        }
        let k =
            ((self.scratch.len() as f64 * FLOOR_PERCENTILE) as usize).min(self.scratch.len() - 1);
        let floor = *self.scratch.select_nth_unstable_by(k, f32::total_cmp).1;
        self.floors.push(floor);
        let limit = floor + self.threshold_db;
        for i in self.usable.clone() {
            let v = db[i];
            if !v.is_finite() {
                continue;
            }
            self.sum_pow[i] += 10f64.powf(f64::from(v) / 10.0);
            if v > self.max_db[i] {
                self.max_db[i] = v;
            }
            if v > limit && !self.dc.contains(&i) {
                self.hits[i] += 1;
            }
        }
        self.frames += 1;
        true
    }

    fn bin_freq(&self, i: usize) -> f64 {
        let n = self.sum_pow.len() as f64;
        self.center_hz as f64 - f64::from(self.rate) / 2.0
            + (i as f64 + 0.5) * f64::from(self.rate) / n
    }

    fn avg_db(&self, i: usize) -> f32 {
        (10.0
            * (self.sum_pow[i] / f64::from(self.frames.max(1)))
                .max(1e-30)
                .log10()) as f32
    }

    /// Turn the collected frames into signals. Bins need `min_hits` frames above the threshold;
    /// signals centred in an exclusion range are dropped.
    #[must_use]
    pub fn finish(&self, min_hits: u32, exclusions: &[Range]) -> HopResult {
        let mut floors = self.floors.clone();
        floors.sort_unstable_by(f32::total_cmp);
        let floor_db = floors.get(floors.len() / 2).copied().unwrap_or(-120.0);
        if self.frames == 0 {
            return HopResult {
                floor_db,
                frames: 0,
                detections: Vec::new(),
            };
        }
        let need = min_hits.min(self.frames).max(1);
        let active = |i: usize| self.hits[i] >= need;
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for i in self.usable.clone() {
            if !active(i) {
                continue;
            }
            match runs.last_mut() {
                Some(r) if i - r.1 <= GAP_BINS + 1 => r.1 = i,
                _ => runs.push((i, i)),
            }
        }
        let mut detections: Vec<Detection> = runs
            .into_iter()
            .map(|(a, b)| self.detection(a, b))
            .filter(|d| !exclusions.iter().any(|e| e.contains(d.freq_hz)))
            .collect();
        detections.sort_by_key(|d| d.freq_hz);
        HopResult {
            floor_db,
            frames: self.frames,
            detections,
        }
    }

    fn detection(&self, a: usize, b: usize) -> Detection {
        let bin_hz = f64::from(self.rate) / self.sum_pow.len() as f64;
        let peak_bin = (a..=b)
            .max_by(|&x, &y| self.avg_db(x).total_cmp(&self.avg_db(y)))
            .unwrap_or(a);
        let peak_avg = self.avg_db(peak_bin);
        let keep = |i: usize| self.avg_db(i) >= peak_avg - BW_DROP_DB;
        let lo = (a..=b).find(|&i| keep(i)).unwrap_or(a);
        let hi = (a..=b).rev().find(|&i| keep(i)).unwrap_or(b);
        let (mut weight, mut moment) = (0.0f64, 0.0f64);
        for i in lo..=hi {
            weight += self.sum_pow[i];
            moment += self.sum_pow[i] * self.bin_freq(i);
        }
        let freq = if weight > 0.0 {
            moment / weight
        } else {
            self.bin_freq(peak_bin)
        };
        let width = hi - lo + 1;
        let core: Vec<f32> = (lo..=hi)
            .map(|i| self.avg_db(i))
            .filter(|&v| v >= peak_avg - CORE_DROP_DB)
            .collect();
        let flatness = if width >= 8 && core.len() >= 4 {
            let mean = core.iter().sum::<f32>() / core.len() as f32;
            (core.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / core.len() as f32).sqrt()
        } else {
            0.0
        };
        let mean_all = (lo..=hi).map(|i| self.avg_db(i)).sum::<f32>() / width as f32;
        let peak_max = (lo..=hi)
            .map(|i| self.max_db[i])
            .fold(f32::NEG_INFINITY, f32::max);
        let max_hits = (lo..=hi).map(|i| self.hits[i]).max().unwrap_or(0);
        Detection {
            freq_hz: freq.max(0.0).round() as u64,
            bw_hz: (width as f64 * bin_hz).round() as u32,
            lo_hz: (self.bin_freq(lo) - bin_hz / 2.0).max(0.0) as u64,
            hi_hz: (self.bin_freq(hi) + bin_hz / 2.0).max(0.0) as u64,
            peak_db: peak_max,
            level_db: peak_avg,
            occupancy: max_hits as f32 / self.frames as f32,
            flatness_db: flatness,
            peakiness_db: peak_avg - mean_all,
            burst_db: (self.max_db[peak_bin] - peak_avg).max(0.0),
            clipped: a <= *self.usable.start() || b >= *self.usable.end(),
        }
    }
}

/// Join a signal that ended at the upper edge of one hop with the one that starts at the lower
/// edge of the next (the hops overlap, so they meet): returns the merged detection.
#[must_use]
pub fn join_edge(low: &Detection, high: &Detection) -> Option<Detection> {
    let touching = low.clipped && high.clipped && high.lo_hz <= low.hi_hz + 5_000;
    if !touching {
        return None;
    }
    let lo = low.lo_hz.min(high.lo_hz);
    let hi = low.hi_hz.max(high.hi_hz);
    let mut merged = if low.level_db >= high.level_db {
        low.clone()
    } else {
        high.clone()
    };
    merged.lo_hz = lo;
    merged.hi_hz = hi;
    merged.bw_hz = u32::try_from(hi - lo).unwrap_or(u32::MAX);
    merged.freq_hz = (lo + hi) / 2;
    merged.peak_db = low.peak_db.max(high.peak_db);
    merged.occupancy = low.occupancy.max(high.occupancy);
    merged.flatness_db = low.flatness_db.min(high.flatness_db);
    merged.clipped = false;
    Some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex32;
    use superhet_dsp::spectrum::{SpectrumConfig, SpectrumProcessor};

    const RATE: u32 = 2_400_000;
    const BINS: usize = 2048;
    const CENTER: u64 = 446_000_000;

    struct Rng(u64);
    impl Rng {
        fn uniform(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 40) as f32 / (1u64 << 24) as f32) - 0.5
        }
        fn gauss(&mut self) -> f32 {
            (0..6).map(|_| self.uniform()).sum::<f32>() * 0.7
        }
    }

    /// A tone or flat comb of `width_hz` at `offset_hz`, active in `duty` of the frames.
    struct Source {
        offset_hz: f64,
        width_hz: f64,
        amp: f32,
        duty: f32,
    }

    /// Frames of synthetic IQ through the real spectrum processor.
    fn frames(sources: &[Source], seconds: f32, seed: u64) -> Vec<Vec<f32>> {
        let mut proc = SpectrumProcessor::new(SpectrumConfig {
            fft_size: BINS,
            bins: BINS,
            fps: 25.0,
            sample_rate: RATE,
        })
        .expect("processor");
        let mut rng = Rng(seed);
        let per_frame = (RATE / 25) as usize;
        let total = (seconds * 25.0) as usize;
        let mut out = Vec::new();
        let mut phase = vec![0.0f64; sources.len() * 16];
        for f in 0..total {
            let on: Vec<bool> = sources
                .iter()
                .enumerate()
                .map(|(k, s)| ((f * 7 + k * 3) % 10) as f32 / 10.0 < s.duty)
                .collect();
            let mut buf = Vec::with_capacity(per_frame);
            for n in 0..per_frame {
                let mut z = Complex32::new(rng.gauss() * 0.004, rng.gauss() * 0.004);
                for (k, s) in sources.iter().enumerate() {
                    if !on[k] {
                        continue;
                    }
                    let lines = if s.width_hz > 0.0 { 12 } else { 1 };
                    for l in 0..lines {
                        let off = if lines == 1 {
                            s.offset_hz
                        } else {
                            s.offset_hz - s.width_hz / 2.0
                                + s.width_hz * l as f64 / (lines - 1) as f64
                        };
                        let t = (f * per_frame + n) as f64 / f64::from(RATE);
                        let ph = std::f64::consts::TAU * off * t + phase[k * 16 + l];
                        z += Complex32::new(ph.cos() as f32, ph.sin() as f32)
                            * (s.amp / (lines as f32).sqrt());
                    }
                }
                buf.push(z);
            }
            for (k, p) in phase.iter_mut().enumerate() {
                *p = (k as f64) * 0.37;
            }
            out.extend(proc.push(&buf));
        }
        out
    }

    fn run(sources: &[Source], seconds: f32) -> HopResult {
        let mut acc = Accumulator::new(CENTER, RATE, BINS, 8.0);
        for f in frames(sources, seconds, 7) {
            assert!(acc.push(&f));
        }
        acc.finish(2, &[])
    }

    #[test]
    fn tones_are_found_at_their_frequencies_and_the_centre_is_masked() {
        let r = run(
            &[
                Source {
                    offset_hz: 300_000.0,
                    width_hz: 0.0,
                    amp: 0.05,
                    duty: 1.0,
                },
                Source {
                    offset_hz: -512_500.0,
                    width_hz: 0.0,
                    amp: 0.02,
                    duty: 1.0,
                },
                Source {
                    offset_hz: 3_000.0,
                    width_hz: 0.0,
                    amp: 0.2,
                    duty: 1.0,
                },
            ],
            2.0,
        );
        assert_eq!(r.detections.len(), 2, "{:?}", r.detections);
        let freqs: Vec<u64> = r.detections.iter().map(|d| d.freq_hz).collect();
        let want = [CENTER - 512_500, CENTER + 300_000];
        for (got, want) in freqs.iter().zip(want) {
            assert!(got.abs_diff(want) < 1_500, "{got} vs {want}");
        }
        assert!(
            r.detections
                .iter()
                .all(|d| d.bw_hz < 12_000 && d.occupancy > 0.95)
        );
        assert!(r.floor_db < -80.0);
    }

    #[test]
    fn a_burst_that_is_on_a_fifth_of_the_time_shows_low_occupancy_and_high_burstiness() {
        let r = run(
            &[Source {
                offset_hz: -200_000.0,
                width_hz: 0.0,
                amp: 0.05,
                duty: 0.2,
            }],
            10.0,
        );
        assert_eq!(r.detections.len(), 1);
        let d = &r.detections[0];
        assert!(
            (0.1..0.5).contains(&d.occupancy),
            "occupancy {} frames {} bw {} burst {}",
            d.occupancy,
            r.frames,
            d.bw_hz,
            d.burst_db
        );
        assert!(d.burst_db > 4.0, "burst {}", d.burst_db);
        assert!(d.freq_hz.abs_diff(CENTER - 200_000) < 1_500);
    }

    #[test]
    fn a_flat_25_khz_signal_is_wide_and_flat() {
        let r = run(
            &[Source {
                offset_hz: 150_000.0,
                width_hz: 22_000.0,
                amp: 0.05,
                duty: 1.0,
            }],
            2.0,
        );
        assert_eq!(r.detections.len(), 1, "{:?}", r.detections);
        let d = &r.detections[0];
        assert!((15_000..32_000).contains(&d.bw_hz), "bw {}", d.bw_hz);
        assert!(d.freq_hz.abs_diff(CENTER + 150_000) < 3_000);
    }

    #[test]
    fn an_edge_signal_is_flagged_and_exclusions_drop_signals() {
        let r = run(
            &[
                Source {
                    offset_hz: 959_000.0,
                    width_hz: 0.0,
                    amp: 0.05,
                    duty: 1.0,
                },
                Source {
                    offset_hz: -400_000.0,
                    width_hz: 0.0,
                    amp: 0.05,
                    duty: 1.0,
                },
            ],
            2.0,
        );
        assert!(r.detections.iter().any(|d| d.clipped));
        let mut acc = Accumulator::new(CENTER, RATE, BINS, 8.0);
        for f in frames(
            &[Source {
                offset_hz: -400_000.0,
                width_hz: 0.0,
                amp: 0.05,
                duty: 1.0,
            }],
            1.0,
            3,
        ) {
            acc.push(&f);
        }
        let skip = Range {
            start_hz: CENTER - 401_000,
            end_hz: CENTER - 399_000,
            label: None,
            watch_dwell_s: None,
        };
        assert!(acc.finish(2, &[skip]).detections.is_empty());
    }

    #[test]
    fn edge_halves_join() {
        let mk = |lo, hi, level| Detection {
            freq_hz: (lo + hi) / 2,
            bw_hz: (hi - lo) as u32,
            lo_hz: lo,
            hi_hz: hi,
            peak_db: level,
            level_db: level,
            occupancy: 1.0,
            flatness_db: 1.0,
            peakiness_db: 1.0,
            burst_db: 0.0,
            clipped: true,
        };
        let a = mk(100_000_000, 100_900_000, -50.0);
        let b = mk(100_880_000, 101_500_000, -52.0);
        let j = join_edge(&a, &b).expect("joined");
        assert_eq!((j.lo_hz, j.hi_hz), (100_000_000, 101_500_000));
        assert!(!j.clipped);
        assert!(join_edge(&a, &mk(102_000_000, 102_500_000, -50.0)).is_none());
    }
}
