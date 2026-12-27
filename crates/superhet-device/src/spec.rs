//! Parsing of the `SUPERHET_DEVICE` specification string.

use crate::{Device, DeviceState, Error, FileConfig, FileDevice, Gain, RtlSdrConfig};

/// Open a device from a spec such as
/// `file:/path/to/capture.cu8?format=cu8&rate=2048000&freq=100000000`.
///
/// # Errors
/// Fails on unknown schemes, malformed parameters or unreadable files.
pub fn open_from_spec(spec: &str) -> Result<Box<dyn Device>, Error> {
    match spec.split_once(':') {
        Some(("file", rest)) => Ok(Box::new(FileDevice::open(FileConfig::parse(rest)?)?)),
        Some(("rtlsdr", rest)) => open_rtlsdr(rest),
        _ => Err(Error::Config(format!(
            "unsupported device spec {spec:?} (expected file:<path>?... or rtlsdr:<index|serial>?...)"
        ))),
    }
}

/// What a device described by `spec` is expected to run with, for a daemon that starts while
/// the source is missing (no dongle plugged in). Nothing is opened.
///
/// # Errors
/// Fails like [`open_from_spec`] on unknown schemes and malformed parameters.
pub fn placeholder_state(spec: &str) -> Result<DeviceState, Error> {
    let state = |driver, center_hz, sample_rate, gain, ppm, bias_tee| DeviceState {
        driver,
        tuner: None,
        center_hz,
        sample_rate,
        gain,
        ppm,
        bias_tee,
        tuning_epoch: 0,
        gains_db: Vec::new(),
    };
    match spec.split_once(':') {
        Some(("file", rest)) => {
            let c = FileConfig::parse(rest)?;
            Ok(state("file", c.center_hz, c.sample_rate, None, 0, false))
        }
        Some(("rtlsdr", rest)) => {
            let c = RtlSdrConfig::parse(rest)?;
            let gain: Gain = c.gain;
            Ok(state(
                "rtlsdr",
                c.center_hz,
                c.sample_rate,
                Some(gain),
                c.ppm,
                c.bias_tee,
            ))
        }
        _ => Err(Error::Config(format!(
            "unsupported device spec {spec:?} (expected file:<path>?... or rtlsdr:<index|serial>?...)"
        ))),
    }
}

#[cfg(feature = "rtlsdr")]
fn open_rtlsdr(rest: &str) -> Result<Box<dyn Device>, Error> {
    Ok(Box::new(crate::RtlSdrDevice::open(
        crate::RtlSdrConfig::parse(rest)?,
    )?))
}

#[cfg(not(feature = "rtlsdr"))]
fn open_rtlsdr(rest: &str) -> Result<Box<dyn Device>, Error> {
    // Still validate the spec so typos are reported before the feature hint.
    crate::RtlSdrConfig::parse(rest)?;
    Err(Error::Config(
        "this build has no RTL-SDR support (rebuild with --features rtlsdr)".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_scheme() {
        assert!(matches!(
            open_from_spec("nonsense:0").map(|_| ()),
            Err(Error::Config(_))
        ));
        assert!(matches!(
            open_from_spec("nonsense").map(|_| ()),
            Err(Error::Config(_))
        ));
    }

    #[test]
    #[cfg(not(feature = "rtlsdr"))]
    fn rtlsdr_without_feature_is_config_error() {
        assert!(matches!(
            open_from_spec("rtlsdr:0").map(|_| ()),
            Err(Error::Config(m)) if m.contains("--features rtlsdr")
        ));
        assert!(matches!(
            open_from_spec("rtlsdr:0?rate=1").map(|_| ()),
            Err(Error::Config(m)) if m.contains("sample rate")
        ));
    }
}
