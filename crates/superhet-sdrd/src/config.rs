//! Environment configuration of the daemon.

use superhet_bus::subjects;

use crate::iqring::{self, IqRingConfig};
use crate::vfo::{DEFAULT_MAX_VFOS, MAX_VFOS_LIMIT};

/// Errors in the environment configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A variable holds an unusable value.
    #[error("{var}: {reason}")]
    Invalid {
        /// Variable name.
        var: &'static str,
        /// What is wrong with it.
        reason: String,
    },
}

/// Longest accepted `SUPERHET_DEVICE_LABEL`.
const MAX_LABEL_CHARS: usize = 64;

/// Spectrum pipeline settings.
#[derive(Debug, Clone, PartialEq)]
pub struct SpectrumSettings {
    /// FFT length.
    pub fft_size: usize,
    /// Published bins per frame.
    pub bins: usize,
    /// Target frames per second.
    pub fps: f32,
    /// dBFS mapped to quantised 0.
    pub min_db: f32,
    /// dBFS mapped to quantised 255.
    pub max_db: f32,
}

/// Daemon configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Device spec (`SUPERHET_DEVICE`); `None` runs health-only.
    pub device_spec: Option<String>,
    /// Device id used in subjects (`SUPERHET_DEVICE_ID`, default `dev0`).
    pub device_id: String,
    /// Human-readable name shown in the device picker (`SUPERHET_DEVICE_LABEL`, optional).
    pub label: Option<String>,
    /// Spectrum settings.
    pub spectrum: SpectrumSettings,
    /// Most VFOs the device runs at once (`SUPERHET_MAX_VFOS`, default 8, at most 64).
    pub max_vfos: usize,
    /// Wideband IQ ring (`SUPERHET_IQ_RING_SECONDS`, default off; `SUPERHET_IQ_RING_MAX_MB`).
    pub iq_ring: IqRingConfig,
}

fn parse<T: std::str::FromStr>(
    get: &impl Fn(&str) -> Option<String>,
    var: &'static str,
    default: T,
) -> Result<T, ConfigError> {
    match get(var) {
        None => Ok(default),
        Some(v) => v.trim().parse().map_err(|_| ConfigError::Invalid {
            var,
            reason: format!("cannot parse {v:?}"),
        }),
    }
}

impl Config {
    /// Read from the process environment.
    ///
    /// # Errors
    /// Fails on unparsable or inconsistent values.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Read through an arbitrary variable lookup (testable).
    ///
    /// # Errors
    /// Fails on unparsable or inconsistent values.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let device_id = get("SUPERHET_DEVICE_ID").unwrap_or_else(|| "dev0".to_owned());
        subjects::state_key(&device_id).map_err(|e| ConfigError::Invalid {
            var: "SUPERHET_DEVICE_ID",
            reason: e.to_string(),
        })?;
        let spectrum = SpectrumSettings {
            fft_size: parse(&get, "SUPERHET_FFT_SIZE", 4096)?,
            bins: parse(&get, "SUPERHET_SPECTRUM_BINS", 2048)?,
            fps: parse(&get, "SUPERHET_SPECTRUM_FPS", 25.0)?,
            min_db: parse(&get, "SUPERHET_SPECTRUM_MIN_DB", -120.0)?,
            max_db: parse(&get, "SUPERHET_SPECTRUM_MAX_DB", 0.0)?,
        };
        if spectrum.min_db >= spectrum.max_db {
            return Err(ConfigError::Invalid {
                var: "SUPERHET_SPECTRUM_MIN_DB",
                reason: "must be below SUPERHET_SPECTRUM_MAX_DB".into(),
            });
        }
        let max_vfos: usize = parse(&get, "SUPERHET_MAX_VFOS", DEFAULT_MAX_VFOS)?;
        if !(1..=MAX_VFOS_LIMIT).contains(&max_vfos) {
            return Err(ConfigError::Invalid {
                var: "SUPERHET_MAX_VFOS",
                reason: format!("must be between 1 and {MAX_VFOS_LIMIT}"),
            });
        }
        let ring_seconds: u32 = parse(&get, "SUPERHET_IQ_RING_SECONDS", 0)?;
        if ring_seconds > iqring::MAX_SECONDS {
            return Err(ConfigError::Invalid {
                var: "SUPERHET_IQ_RING_SECONDS",
                reason: format!("at most {} (0 = off)", iqring::MAX_SECONDS),
            });
        }
        let ring_mb: u64 = parse(&get, "SUPERHET_IQ_RING_MAX_MB", iqring::DEFAULT_MAX_MB)?;
        if !(1..=iqring::MAX_MAX_MB).contains(&ring_mb) {
            return Err(ConfigError::Invalid {
                var: "SUPERHET_IQ_RING_MAX_MB",
                reason: format!("must be between 1 and {}", iqring::MAX_MAX_MB),
            });
        }
        let label = get("SUPERHET_DEVICE_LABEL")
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty());
        if let Some(l) = &label
            && (l.chars().count() > MAX_LABEL_CHARS || l.chars().any(char::is_control))
        {
            return Err(ConfigError::Invalid {
                var: "SUPERHET_DEVICE_LABEL",
                reason: format!("at most {MAX_LABEL_CHARS} printable characters"),
            });
        }
        Ok(Self {
            device_spec: get("SUPERHET_DEVICE").filter(|s| !s.trim().is_empty()),
            device_id,
            label,
            spectrum,
            max_vfos,
            iq_ring: IqRingConfig {
                seconds: ring_seconds,
                max_bytes: ring_mb * 1024 * 1024,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults() {
        let c = Config::from_lookup(lookup(&[])).expect("defaults");
        assert_eq!(c.device_spec, None);
        assert_eq!(c.device_id, "dev0");
        assert_eq!(c.label, None);
        assert_eq!(c.spectrum.fft_size, 4096);
        assert_eq!(c.spectrum.bins, 2048);
        assert_eq!(c.max_vfos, 8);
    }

    #[test]
    fn max_vfos_is_configurable_within_bounds() {
        let c = Config::from_lookup(lookup(&[("SUPERHET_MAX_VFOS", "16")])).expect("valid");
        assert_eq!(c.max_vfos, 16);
        for bad in ["0", "65", "many"] {
            assert!(
                Config::from_lookup(lookup(&[("SUPERHET_MAX_VFOS", bad)])).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_iq_ring_is_off_by_default_and_bounded() {
        let c = Config::from_lookup(lookup(&[])).expect("defaults");
        assert!(!c.iq_ring.enabled());
        assert_eq!(c.iq_ring.max_bytes, 512 * 1024 * 1024);
        let c = Config::from_lookup(lookup(&[
            ("SUPERHET_IQ_RING_SECONDS", "60"),
            ("SUPERHET_IQ_RING_MAX_MB", "256"),
        ]))
        .expect("valid");
        assert_eq!((c.iq_ring.seconds, c.iq_ring.max_bytes), (60, 256 << 20));
        for (var, bad) in [
            ("SUPERHET_IQ_RING_SECONDS", "301"),
            ("SUPERHET_IQ_RING_SECONDS", "-1"),
            ("SUPERHET_IQ_RING_MAX_MB", "0"),
            ("SUPERHET_IQ_RING_MAX_MB", "9000"),
        ] {
            assert!(
                Config::from_lookup(lookup(&[(var, bad)])).is_err(),
                "{var}={bad}"
            );
        }
    }

    #[test]
    fn label_is_trimmed_and_bounded() {
        let c = Config::from_lookup(lookup(&[("SUPERHET_DEVICE_LABEL", "  Roof antenna ")]))
            .expect("valid");
        assert_eq!(c.label.as_deref(), Some("Roof antenna"));
        let c = Config::from_lookup(lookup(&[("SUPERHET_DEVICE_LABEL", "  ")])).expect("blank");
        assert_eq!(c.label, None);
        let long = "x".repeat(65);
        for bad in [long.as_str(), "a\nb"] {
            assert!(
                Config::from_lookup(lookup(&[("SUPERHET_DEVICE_LABEL", bad)])).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn overrides_and_validation() {
        let c = Config::from_lookup(lookup(&[
            ("SUPERHET_DEVICE", "file:/x.cu8?rate=1"),
            ("SUPERHET_DEVICE_ID", "rtl1"),
            ("SUPERHET_SPECTRUM_FPS", "10"),
        ]))
        .expect("valid");
        assert_eq!(c.device_spec.as_deref(), Some("file:/x.cu8?rate=1"));
        assert_eq!(c.spectrum.fps, 10.0);
        assert!(Config::from_lookup(lookup(&[("SUPERHET_DEVICE_ID", "a.b")])).is_err());
        assert!(Config::from_lookup(lookup(&[("SUPERHET_FFT_SIZE", "big")])).is_err());
        assert!(Config::from_lookup(lookup(&[("SUPERHET_SPECTRUM_MIN_DB", "5")])).is_err());
    }
}
