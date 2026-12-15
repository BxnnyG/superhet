//! The band-plan prior of the classifier: a data file (`data/bandplan.json`, ITU Region 1 /
//! Germany) of ranges with the bandwidth and behaviour that go with them, each with its source.
//!
//! Like the web overlay (`docs/bandplan.md`) this is curated by hand: there is no machine-readable
//! source. Entries that were not checked against a primary source are `approx`.

use std::sync::OnceLock;

use serde::Deserialize;

/// Expected spectrum shape of a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    /// Flat top (digital modulation: TETRA, DAB, GSM, DMR).
    Flat,
    /// A peak with skirts (analog FM / AM).
    Peaked,
    /// No expectation.
    Any,
}

/// Expected temporal behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Behaviour {
    /// On all the time (broadcast, control channels).
    Continuous,
    /// Transmissions come and go.
    Bursty,
    /// No expectation.
    Any,
}

/// One range of the plan.
#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    /// Stable id of the service (`tetra`, `pocsag`, ...).
    pub class: String,
    /// Display name.
    pub label: String,
    /// Lower edge, MHz.
    pub lo_mhz: f64,
    /// Upper edge, MHz.
    pub hi_mhz: f64,
    /// Expected occupied bandwidth, kHz (min, max).
    pub bw_khz: [f64; 2],
    /// Expected shape.
    pub shape: Shape,
    /// Expected behaviour.
    pub behaviour: Behaviour,
    /// Channel raster origin, MHz.
    #[serde(default)]
    pub origin_mhz: Option<f64>,
    /// Channel raster step, kHz.
    #[serde(default)]
    pub step_khz: Option<f64>,
    /// VFO mode to listen with (`nfm`, `am`, `wfm`), if the service can be listened to directly.
    #[serde(default)]
    pub mode: Option<String>,
    /// VFO bandwidth for that mode, Hz.
    #[serde(default)]
    pub vfo_bw: Option<u32>,
    /// First-party plugin that decodes it.
    #[serde(default)]
    pub plugin: Option<String>,
    /// Where the entry comes from.
    pub source: String,
    /// Not checked against a primary source.
    pub approx: bool,
}

impl Entry {
    /// Lower edge, Hz.
    #[must_use]
    pub fn lo_hz(&self) -> u64 {
        (self.lo_mhz * 1e6).round() as u64
    }

    /// Upper edge, Hz.
    #[must_use]
    pub fn hi_hz(&self) -> u64 {
        (self.hi_mhz * 1e6).round() as u64
    }

    /// Distance of `freq_hz` to the nearest raster channel, Hz, if the entry has a raster.
    #[must_use]
    pub fn raster_offset_hz(&self, freq_hz: u64) -> Option<f64> {
        let (origin, step) = (self.origin_mhz? * 1e6, self.step_khz? * 1e3);
        let n = ((freq_hz as f64 - origin) / step).round();
        Some((freq_hz as f64 - (origin + n * step)).abs())
    }
}

/// The built-in plan.
///
/// # Panics
/// Never in a release: the file is checked by a test.
#[must_use]
pub fn entries() -> &'static [Entry] {
    static PLAN: OnceLock<Vec<Entry>> = OnceLock::new();
    PLAN.get_or_init(|| {
        serde_json::from_str(include_str!("../data/bandplan.json")).unwrap_or_default()
    })
}

/// The entries whose range contains `freq_hz`.
pub fn covering(freq_hz: u64) -> impl Iterator<Item = &'static Entry> {
    entries()
        .iter()
        .filter(move |e| (e.lo_hz()..=e.hi_hz()).contains(&freq_hz))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_file_parses_and_is_sane() {
        let plan = entries();
        assert!(plan.len() > 30, "plan failed to parse");
        for e in plan {
            assert!(e.lo_hz() < e.hi_hz(), "{}", e.class);
            assert!(e.bw_khz[0] <= e.bw_khz[1], "{}", e.class);
            assert!(!e.source.is_empty(), "{} has no source", e.class);
            assert_eq!(e.origin_mhz.is_some(), e.step_khz.is_some(), "{}", e.class);
        }
    }

    #[test]
    fn raster_offsets() {
        let pmr = entries()
            .iter()
            .find(|e| e.class == "pmr446")
            .expect("pmr446");
        assert!(pmr.raster_offset_hz(446_018_750).expect("raster") < 1.0);
        assert!(pmr.raster_offset_hz(446_012_500).expect("raster") > 5_000.0);
    }
}
