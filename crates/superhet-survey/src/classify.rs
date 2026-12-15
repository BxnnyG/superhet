//! Classification, cheapest evidence first: the band-plan prior, then bandwidth and spectrum
//! shape, then temporal behaviour. A confirmation probe (a decoder that found sync) can raise a
//! result to certainty; probes only ever report that they found sync, never message content.
//!
//! Every result carries its evidence so the UI can show why it believes what it believes.
//! Without a probe the confidence is capped at [`MAX_WITHOUT_PROBE`].

use serde::{Deserialize, Serialize};

use crate::bandplan::{Behaviour, Entry, Shape, covering};

/// Highest confidence a classification can reach without a probe.
pub const MAX_WITHOUT_PROBE: f32 = 0.85;
/// Confidence of a result confirmed by a decoder sync check.
pub const PROBED: f32 = 0.97;

/// One reason for a classification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// `prior` (band plan), `shape` (bandwidth / spectrum shape), `behaviour` (occupancy over
    /// time) or `probe` (decoder sync).
    pub kind: String,
    /// What was seen.
    pub detail: String,
    /// Contribution to the confidence (negative = speaks against).
    pub weight: f32,
}

/// What the UI may offer for a classified channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggest {
    /// VFO mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// VFO bandwidth, Hz.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bandwidth_hz: Option<u32>,
    /// First-party decoder plugin id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
}

/// A classification with its evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    /// Service id (`tetra`, `pocsag`, `unknown`, ...).
    pub class: String,
    /// Display name.
    pub label: String,
    /// 0..=1.
    pub confidence: f32,
    /// Why.
    pub evidence: Vec<Evidence>,
    /// Runner-up classes with their confidence.
    pub alternatives: Vec<(String, f32)>,
    /// Actions that make sense for this class.
    pub suggest: Suggest,
}

/// The measured features of a channel (aggregated over its observations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Features {
    /// Centre, Hz.
    pub freq_hz: u64,
    /// Occupied bandwidth, Hz.
    pub bw_hz: u32,
    /// Level variation inside the top 10 dB, dB (0 = not measurable).
    pub flatness_db: f32,
    /// Peak minus mean level, dB.
    pub peakiness_db: f32,
    /// Max hold minus mean, dB.
    pub burst_db: f32,
    /// Share of the observed time the signal was present, 0..=1.
    pub occupancy: f32,
    /// The bandwidth is a lower bound (the signal reaches the edge of a hop).
    pub clipped: bool,
}

fn ev(kind: &str, detail: String, weight: f32) -> Evidence {
    Evidence {
        kind: kind.to_owned(),
        detail,
        weight,
    }
}

fn khz(hz: f64) -> String {
    if hz >= 1e6 {
        format!("{:.2} MHz", hz / 1e6)
    } else {
        format!("{:.1} kHz", hz / 1e3)
    }
}

fn score(e: &Entry, f: &Features) -> (f32, Vec<Evidence>) {
    let mut evidence = Vec::new();
    let span_mhz = e.hi_mhz - e.lo_mhz;
    let prior = if span_mhz <= 0.2 {
        0.6
    } else if span_mhz <= 1.0 {
        0.5
    } else if span_mhz <= 10.0 {
        0.4
    } else if span_mhz <= 60.0 {
        0.3
    } else {
        0.2
    };
    evidence.push(ev(
        "prior",
        format!(
            "{:.3}-{:.3} MHz: {}{} ({})",
            e.lo_mhz,
            e.hi_mhz,
            e.label,
            if e.approx { ", approximate" } else { "" },
            e.source
        ),
        prior,
    ));
    let mut total = prior;

    let (min, max) = (e.bw_khz[0] * 1e3, e.bw_khz[1] * 1e3);
    let bw = f64::from(f.bw_hz);
    let in_range = if f.clipped {
        bw <= max * 1.2
    } else {
        (min * 0.8..=max * 1.2).contains(&bw)
    };
    let w = if in_range {
        0.25
    } else if (min * 0.5..=max * 2.0).contains(&bw) {
        -0.1
    } else {
        -0.3
    };
    evidence.push(ev(
        "shape",
        format!(
            "bandwidth {}{} {} the expected {}-{}",
            if f.clipped { ">= " } else { "" },
            khz(bw),
            if in_range { "fits" } else { "misses" },
            khz(min),
            khz(max)
        ),
        w,
    ));
    total += w;

    let measurable = f.flatness_db > 0.0;
    match e.shape {
        Shape::Flat if measurable => {
            let flat = f.flatness_db < 2.5;
            let w = if flat { 0.1 } else { -0.1 };
            evidence.push(ev(
                "shape",
                format!(
                    "{} spectrum (flatness {:.1} dB)",
                    if flat { "flat-top" } else { "not flat-top" },
                    f.flatness_db
                ),
                w,
            ));
            total += w;
        }
        Shape::Peaked if f.peakiness_db > 0.0 => {
            let peaked = f.peakiness_db >= 3.0;
            let w = if peaked { 0.08 } else { -0.08 };
            evidence.push(ev(
                "shape",
                format!(
                    "{} spectrum (peak {:.1} dB over mean)",
                    if peaked { "peaked" } else { "not peaked" },
                    f.peakiness_db
                ),
                w,
            ));
            total += w;
        }
        _ => {}
    }

    match e.behaviour {
        Behaviour::Continuous => {
            let w = if f.occupancy > 0.85 { 0.1 } else { -0.1 };
            evidence.push(ev(
                "behaviour",
                format!(
                    "present {:.0} % of the time ({} expected)",
                    f.occupancy * 100.0,
                    "continuous"
                ),
                w,
            ));
            total += w;
        }
        Behaviour::Bursty => {
            let bursty = f.occupancy < 0.7 || f.burst_db >= 4.0;
            let w = if bursty { 0.07 } else { -0.05 };
            evidence.push(ev(
                "behaviour",
                format!(
                    "present {:.0} % of the time, burst {:.1} dB ({} expected)",
                    f.occupancy * 100.0,
                    f.burst_db,
                    "bursty"
                ),
                w,
            ));
            total += w;
        }
        Behaviour::Any => {}
    }

    if let Some(off) = e.raster_offset_hz(f.freq_hz) {
        let tol = (e.step_khz.unwrap_or(12.5) * 1e3 * 0.15).max(1_500.0);
        if off <= tol {
            evidence.push(ev(
                "prior",
                format!("on the channel raster (off by {off:.0} Hz)"),
                0.05,
            ));
            total += 0.05;
        }
    }
    (total.max(0.0), evidence)
}

fn suggest(e: &Entry) -> Suggest {
    Suggest {
        mode: e.mode.clone(),
        bandwidth_hz: e.vfo_bw,
        plugin_id: e.plugin.clone(),
    }
}

/// Classify a channel from its measured features.
#[must_use]
pub fn classify(f: &Features) -> Classification {
    let mut scored: Vec<(f32, Vec<Evidence>, &Entry)> = covering(f.freq_hz)
        .map(|e| {
            let (s, evidence) = score(e, f);
            (s, evidence, e)
        })
        .filter(|(s, _, _)| *s >= 0.2)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some((raw, evidence, best)) = scored.first().cloned() else {
        return unknown(f);
    };
    let confidence = raw.min(MAX_WITHOUT_PROBE);
    let mut alternatives: Vec<(String, f32)> = Vec::new();
    for (s, _, e) in scored.iter().skip(1) {
        if e.class != best.class && !alternatives.iter().any(|(c, _)| *c == e.class) {
            alternatives.push((e.class.clone(), s.min(MAX_WITHOUT_PROBE)));
        }
        if alternatives.len() == 2 {
            break;
        }
    }
    Classification {
        class: best.class.clone(),
        label: best.label.clone(),
        confidence,
        evidence,
        alternatives,
        suggest: suggest(best),
    }
}

fn unknown(f: &Features) -> Classification {
    let wide = f.bw_hz >= 100_000;
    let flat = f.flatness_db > 0.0 && f.flatness_db < 2.5;
    let (class, label, detail) = match (wide, flat) {
        (true, true) => (
            "unknown_wideband",
            "Unknown wideband signal",
            "wide flat-top signal outside any known allocation (digital broadcast or cellular?)",
        ),
        (true, false) => (
            "unknown_wideband",
            "Unknown wideband signal",
            "wide signal outside any known allocation",
        ),
        _ => (
            "unknown",
            "Unknown signal",
            "no band-plan entry fits this frequency and shape",
        ),
    };
    Classification {
        class: class.to_owned(),
        label: label.to_owned(),
        confidence: 0.1,
        evidence: vec![ev(
            "shape",
            format!("{detail}; bandwidth {}", khz(f64::from(f.bw_hz))),
            0.1,
        )],
        alternatives: Vec::new(),
        suggest: Suggest {
            mode: None,
            bandwidth_hz: None,
            plugin_id: None,
        },
    }
}

/// Fold in the outcome of a decoder sync probe. A confirmation sets the class and lifts the
/// confidence to [`PROBED`]; a failed probe lowers the confidence of that class a little (a
/// probe is short, silence is no proof).
pub fn apply_probe(c: &mut Classification, class: &str, label: &str, synced: bool, detail: &str) {
    if synced {
        if c.class != class {
            c.alternatives.insert(0, (c.class.clone(), c.confidence));
            c.alternatives.truncate(2);
            class.clone_into(&mut c.class);
            label.clone_into(&mut c.label);
        }
        c.confidence = PROBED;
        c.evidence.push(ev("probe", detail.to_owned(), 0.5));
    } else if c.class == class {
        c.confidence = (c.confidence - 0.1).max(0.0);
        c.evidence.push(ev("probe", detail.to_owned(), -0.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feat(freq_hz: u64, bw_hz: u32, flat: f32, peak: f32, burst: f32, occ: f32) -> Features {
        Features {
            freq_hz,
            bw_hz,
            flatness_db: flat,
            peakiness_db: peak,
            burst_db: burst,
            occupancy: occ,
            clipped: false,
        }
    }

    /// (frequency, features, expected class)
    #[test]
    fn the_table_of_known_signals() {
        let table: &[(&str, Features, &str)] = &[
            (
                "FM broadcast",
                feat(93_300_000, 190_000, 4.0, 8.0, 1.0, 1.0),
                "fm_broadcast",
            ),
            (
                "DAB block 11D",
                feat(222_064_000, 1_536_000, 0.8, 0.5, 0.5, 1.0),
                "dab",
            ),
            (
                "airband AM voice",
                feat(125_100_000, 8_000, 0.0, 12.0, 8.0, 0.2),
                "airband_am",
            ),
            (
                "TETRA BS carrier",
                feat(392_512_500, 25_000, 1.2, 1.0, 0.8, 0.99),
                "tetra",
            ),
            (
                "TETRA 420 MHz",
                feat(421_000_000, 24_000, 1.0, 1.0, 0.8, 0.97),
                "tetra",
            ),
            (
                "PMR446 analog",
                feat(446_018_750, 10_000, 0.0, 9.0, 6.0, 0.15),
                "pmr446",
            ),
            (
                "POCSAG 466",
                feat(466_075_000, 12_000, 0.0, 6.0, 7.0, 0.1),
                "pocsag",
            ),
            (
                "AIS 1",
                feat(161_975_000, 14_000, 1.0, 3.0, 8.0, 0.2),
                "ais",
            ),
            (
                "APRS",
                feat(144_800_000, 12_000, 0.0, 6.0, 8.0, 0.05),
                "aprs",
            ),
            (
                "ADS-B",
                feat(1_090_000_000, 1_900_000, 3.0, 4.0, 15.0, 0.1),
                "adsb",
            ),
            (
                "GSM-R",
                feat(922_400_000, 200_000, 1.4, 1.0, 0.8, 0.99),
                "gsmr",
            ),
            (
                "DVB-T clipped",
                Features {
                    clipped: true,
                    ..feat(522_000_000, 1_900_000, 0.9, 0.5, 0.4, 1.0)
                },
                "dvbt",
            ),
        ];
        for (name, f, want) in table {
            let c = classify(f);
            assert_eq!(
                c.class, *want,
                "{name}: got {} ({:.2}) {:?}",
                c.class, c.confidence, c.alternatives
            );
            assert!(c.confidence <= MAX_WITHOUT_PROBE);
            assert!(c.evidence.iter().any(|e| e.kind == "prior"), "{name}");
        }
    }

    #[test]
    fn shape_decides_between_analog_and_digital_pmr() {
        let analog = classify(&feat(446_031_250, 11_000, 0.0, 9.0, 6.0, 0.2));
        let digital = classify(&feat(446_031_250, 8_000, 1.2, 0.5, 5.0, 0.2));
        assert_eq!(analog.class, "pmr446");
        assert_eq!(digital.class, "pmr446_digital");
    }

    #[test]
    fn nothing_fits_gives_a_low_confidence_unknown() {
        let c = classify(&feat(700_500_000, 300_000, 3.0, 2.0, 1.0, 0.5));
        assert!(c.class.starts_with("unknown"), "{}", c.class);
        assert!(c.confidence <= 0.2);
        let narrow = classify(&feat(45_000_000, 9_000, 0.0, 6.0, 5.0, 0.3));
        assert_eq!(narrow.class, "unknown");
    }

    #[test]
    fn a_probe_confirms_and_a_failed_one_only_dents() {
        let mut c = classify(&feat(466_075_000, 12_000, 0.0, 6.0, 7.0, 0.1));
        let before = c.confidence;
        apply_probe(&mut c, "pocsag", "POCSAG", false, "no sync in 20 s");
        assert!(c.confidence < before);
        apply_probe(&mut c, "pocsag", "POCSAG", true, "POCSAG sync at 1200 baud");
        assert_eq!(c.confidence, PROBED);
        assert_eq!(c.evidence.last().expect("evidence").kind, "probe");
    }

    #[test]
    fn suggestions_carry_the_listening_mode_and_decoder() {
        let c = classify(&feat(466_075_000, 12_000, 0.0, 6.0, 7.0, 0.1));
        assert_eq!(c.suggest.mode.as_deref(), Some("nfm"));
        assert_eq!(
            c.suggest.plugin_id.as_deref(),
            Some("org.superhet.decoder.pocsag")
        );
    }
}
