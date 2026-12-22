//! Golden test of the DRM plugin with the real Dream: a synthetic DRM recording
//! (`tests/drm/mode-b-10khz.cs8`, made with Dream's own transmitter, see `tests/drm/README.md`) goes
//! through the real `superhet-plugin-adapter drm` binary and Dream, fed like the plugin host feeds
//! it (complex baseband, 48 kHz, 0 Hz IF), and the station label, the mode, the bit rate and the
//! decoded audio are checked.
//!
//! Needs Dream 2.4 or newer (`dream` on `PATH` or `SUPERHET_DREAM_PATH`) with the FAAD2 DRM
//! library, which the Docker image has (its build runs the same recording through Dream, see
//! `deploy/docker/dream-selftest.py`); the test skips with a message when they are missing. It runs
//! in real time, a little over ten seconds.

#[path = "drm/harness.rs"]
mod harness;

use harness::*;
use serde_json::json;
use superhet_plugin_protocol::framed::FrameKind;

/// The recording is cs8 (signed 8 bit I and Q): the host sends cs16.
fn recording_as_cs16() -> Vec<u8> {
    let cs8 = std::fs::read(fixtures().join("mode-b-10khz.cs8")).expect("recording");
    cs8.iter()
        .flat_map(|byte| (i16::from(*byte as i8) * 256).to_le_bytes())
        .collect()
}

/// Power of `freq` in the mono s16le audio, relative to its total power (Goertzel).
fn tone_share(audio: &[u8], freq: f64) -> f64 {
    let samples: Vec<f64> = audio
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f64::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect();
    let n = samples.len() as f64;
    let w = 2.0 * std::f64::consts::PI * freq / 48_000.0;
    let (mut s1, mut s2) = (0.0, 0.0);
    for x in &samples {
        let s = x + 2.0 * w.cos() * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    let power = s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2;
    let total: f64 = samples.iter().map(|x| x * x).sum();
    if total == 0.0 {
        0.0
    } else {
        // A pure tone of amplitude a gives power (a n / 2)^2 and total a^2 n / 2.
        2.0 * power / (n * total)
    }
}

#[test]
fn the_recorded_station_is_decoded_with_label_mode_bit_rate_and_audio() {
    let mut rig = start_with(Tool::Real, "null", Feed::Recording(recording_as_cs16()));
    // Without a usable Dream the plugin says so and stays idle.
    rig.host.wait_for("the tool state", 15, |f| {
        last_status(f).is_some_and(|s| s["tool"]["state"] != json!(null))
    });
    let state = last_status(&rig.host.frames).expect("status")["tool"]["state"].clone();
    if state != "ready" {
        eprintln!(
            "SKIP: no usable Dream (state {state}); install Dream 2.4 or newer, see docs/plugins-drm.md"
        );
        return;
    }
    rig.host.wait_for("the service", 40, |f| {
        count(f, "drm.service") >= 1 && audio_bytes(f) > 150_000
    });
    // AAC needs the FAAD2 DRM library; without it Dream decodes nothing to play.
    let codecs = last_status(&rig.host.frames).expect("status")["tool"]["codecs"].clone();
    assert_eq!(codecs["aac"], "ready", "{codecs}");

    let all = events(&rig.host.frames);
    let find = |kind: &str| all.iter().find(|e| e["type"] == kind).expect(kind)["data"].clone();
    let signal = find("drm.signal");
    assert_eq!(signal["locked"], true);
    let mode = find("drm.mode");
    assert_eq!(
        (
            mode["robustness"].as_str(),
            mode["bandwidth_khz"].as_f64(),
            mode["msc_mode"].as_str(),
            mode["sdc_mode"].as_str(),
            mode["interleaver"].as_str()
        ),
        (
            Some("B"),
            Some(10.0),
            Some("64-QAM"),
            Some("16-QAM"),
            Some("long")
        )
    );
    let service = find("drm.service");
    assert_eq!(
        (
            service["label"].as_str(),
            service["id"].as_str(),
            service["codec"].as_str(),
            service["audio"].as_bool(),
            service["playable"].as_bool()
        ),
        (
            Some("Superhet Test"),
            Some("4D2"),
            Some("AAC"),
            Some(true),
            Some(true)
        )
    );
    let rate = service["bitrate_kbps"].as_f64().expect("bit rate");
    assert!((20.0..22.0).contains(&rate), "{rate} kbit/s");
    assert_events_match_the_manifest(&rig.host.frames);

    // The status shows the quality of a clean synthetic signal.
    let status = payloads(&rig.host.frames, FrameKind::Status)
        .into_iter()
        .rev()
        .find(|s| s["locked"] == true && s["signal"]["snr_db"].is_number())
        .expect("a locked status");
    assert!(status["signal"]["snr_db"].as_f64().expect("snr") > 15.0);
    assert_eq!(status["stages"]["fac"], "ok");
    assert_eq!(status["stages"]["sdc"], "ok");

    // The audio is the 440 Hz tone the transmitter was given, not noise.
    let audio: Vec<u8> = rig
        .host
        .frames
        .iter()
        .filter(|f| f.kind == FrameKind::Audio)
        .flat_map(|f| f.payload.clone())
        .collect();
    // The tone is amplitude-modulated at 2 Hz (sidebands at 438 and 442 Hz): look at a few Hz.
    let share: f64 = (436..=444)
        .map(|hz| tone_share(&audio, f64::from(hz)))
        .sum();
    assert!(
        share > 0.5,
        "only {share:.2} of the audio power is around 440 Hz"
    );
    let elsewhere: f64 = [200.0, 700.0, 1000.0, 2000.0]
        .iter()
        .map(|hz| tone_share(&audio, *hz))
        .sum();
    assert!(
        elsewhere < 0.1,
        "{elsewhere:.2} of the power is off the tone"
    );
    assert!(rig.stop().success());
}
