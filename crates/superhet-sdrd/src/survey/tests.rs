//! The survey against a mock device and synthetic spectrum frames: it finds a transmitter at a
//! known frequency and, above all, gives the device back the moment a user wants it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use superhet_bus::spectrum::SpectrumFrame;
use superhet_bus::tap::ClaimAcquire;
use superhet_device::{DeviceControl, DeviceState, Error, Gain, TuneRequest};
use superhet_survey::report::Report;
use superhet_survey::{Config, Mode, Range};
use tokio::sync::watch;

use super::{ProbeTuning, ReportSink, Survey, candidates, on_air};
use crate::controller::Controller;
use crate::scanner::ScanProbe;
use crate::scanner::plan::Frame;
use crate::tap::TapShared;
use superhet_survey::Detection;
use superhet_survey::probe::Tool;

const TX_HZ: u64 = 102_000_000;
const RATE: u32 = 2_400_000;
const BINS: usize = 2048;

struct Mock {
    state: Mutex<DeviceState>,
}

impl DeviceControl for Mock {
    fn state(&self) -> DeviceState {
        self.state.lock().expect("state").clone()
    }

    fn apply(&self, request: &TuneRequest) -> Result<DeviceState, Error> {
        let mut s = self.state.lock().expect("state");
        s.center_hz = request.center_hz.unwrap_or(s.center_hz);
        s.sample_rate = request.sample_rate.unwrap_or(s.sample_rate);
        s.tuning_epoch += 1;
        Ok(s.clone())
    }
}

struct Rig {
    controller: Arc<Controller>,
    control: Arc<Mock>,
    survey: Survey,
    reports: Arc<Mutex<Vec<Report>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn rig(decoders: usize) -> Rig {
    rig_with(decoders, TX_HZ, None)
}

/// What the probe tests add: the transmitter is a 12 kHz burst on a pager frequency and the
/// pipeline also delivers IQ to the probe feed.
struct Pager {
    tuning: ProbeTuning,
}

fn rig_with(decoders: usize, tx_hz: u64, pager: Option<Pager>) -> Rig {
    let control = Arc::new(Mock {
        state: Mutex::new(DeviceState {
            driver: "mock",
            tuner: None,
            center_hz: 100_000_000,
            sample_rate: 1_024_000,
            gain: Some(Gain::Auto),
            ppm: 0,
            bias_tee: false,
            tuning_epoch: 0,
            gains_db: vec![0.0],
        }),
    });
    let (tx, _rx) = watch::channel(None);
    let controller = Arc::new(Controller::new(
        "dev0".into(),
        Arc::clone(&control) as Arc<dyn DeviceControl>,
        Arc::default(),
        tx,
    ));
    controller.refresh();
    let probe = Arc::new(ScanProbe::default());
    let taps = Arc::new(TapShared::default());
    let _ = decoders;
    let reports = Arc::new(Mutex::new(Vec::new()));
    let sink: ReportSink = {
        let reports = Arc::clone(&reports);
        Box::new(move |bytes| {
            if let Ok(r) = serde_json::from_slice::<Report>(&bytes) {
                reports.lock().expect("reports").push(r);
            }
        })
    };
    let (bursty, tuning) = match pager {
        Some(p) => (true, p.tuning),
        None => (false, ProbeTuning::default()),
    };
    let survey = Survey::spawn_tuned(
        Arc::clone(&controller),
        Arc::clone(&probe),
        Arc::clone(&taps),
        sink,
        tuning,
    );
    // The "pipeline": a frame at the current tuning every 20 ms, with a transmitter at TX_HZ.
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (probe, control, stop) = (probe, Arc::clone(&control), Arc::clone(&stop));
        let taps = Arc::clone(&taps);
        std::thread::spawn(move || {
            let mut n = 0u64;
            while !stop.load(Ordering::Acquire) {
                let s = control.state();
                let mut db: Vec<f32> = (0..BINS)
                    .map(|i| -90.0 + ((i as u64 * 31 + n * 17) % 7) as f32 * 0.2)
                    .collect();
                let offset = tx_hz as f64 - s.center_hz as f64 + f64::from(s.sample_rate) / 2.0;
                let bin = offset / f64::from(s.sample_rate) * BINS as f64;
                // A pager sends 200 ms in every 600 ms and is 12 kHz wide.
                let on = !bursty || (n / 10).is_multiple_of(3);
                let half = if bursty { 5 } else { 2 };
                if on && bin >= 0.0 && bin < BINS as f64 {
                    let b = bin as usize;
                    for v in &mut db[b.saturating_sub(half)..=(b + half).min(BINS - 1)] {
                        *v = -50.0;
                    }
                }
                if bursty {
                    // The same 20 ms as IQ for the decoder probes: an FM carrier with a tone.
                    let per = (f64::from(s.sample_rate) * 0.02) as usize;
                    let off = tx_hz as f64 - s.center_hz as f64;
                    let samples = (0..per)
                        .map(|i| {
                            let t = (n as usize * per + i) as f64 / f64::from(s.sample_rate);
                            let ph = std::f64::consts::TAU * off * t
                                + 3.0 * (std::f64::consts::TAU * 1_000.0 * t).sin();
                            superhet_device::Complex32::new(
                                0.5 * ph.cos() as f32,
                                0.5 * ph.sin() as f32,
                            )
                        })
                        .collect();
                    taps.probe.push(&superhet_device::IqBlock {
                        center_hz: s.center_hz,
                        sample_rate: s.sample_rate,
                        tuning_epoch: s.tuning_epoch,
                        samples,
                    });
                }
                let frame =
                    SpectrumFrame::quantize(s.center_hz, s.sample_rate, 0, -120.0, 0.0, &db);
                probe.offer(&frame.encode());
                n += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
    Rig {
        controller,
        control,
        survey,
        reports,
        stop,
    }
}

fn config(mode: Mode) -> Config {
    Config {
        ranges: vec![Range {
            start_hz: 101_000_000,
            end_hz: 103_500_000,
            label: None,
            watch_dwell_s: None,
        }],
        sample_rate: RATE,
        discovery_dwell_ms: 500,
        mode,
        resume_after_s: 1,
        ..Config::default()
    }
}

fn survey_state(rig: &Rig) -> String {
    let doc: serde_json::Value =
        serde_json::from_str(&rig.controller.latest().expect("state")).expect("json");
    doc["survey"]["state"].as_str().unwrap_or("none").to_owned()
}

fn waiting_for(rig: &Rig) -> String {
    let doc: serde_json::Value =
        serde_json::from_str(&rig.controller.latest().expect("state")).expect("json");
    doc["survey"]["waiting_for"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn the_survey_finds_a_transmitter_at_its_frequency() {
    let rig = rig(0);
    rig.survey.start(config(Mode::Dedicated)).expect("start");
    wait_until("a report with the transmitter", 12, || {
        rig.reports.lock().expect("reports").iter().any(|r| {
            r.detections
                .iter()
                .any(|d| d.freq_hz.abs_diff(TX_HZ) < 3_000)
        })
    });
    assert_eq!(survey_state(&rig), "running");
    let reports = rig.reports.lock().expect("reports");
    assert!(reports.iter().all(Report::is_sane));
}

#[test]
fn a_user_tune_makes_the_survey_yield_and_it_never_overwrites_the_tuning() {
    let rig = rig(0);
    rig.survey.start(config(Mode::Dedicated)).expect("start");
    wait_until("running", 5, || survey_state(&rig) == "running");
    let user = TuneRequest {
        center_hz: Some(433_000_000),
        ..TuneRequest::default()
    };
    rig.controller.tune(&user).expect("user tune");
    wait_until("waiting", 3, || survey_state(&rig) == "waiting");
    assert!(!waiting_for(&rig).is_empty());
    // The user's tuning stays for the whole quiet time.
    for _ in 0..30 {
        assert_eq!(rig.control.state().center_hz, 433_000_000);
        std::thread::sleep(Duration::from_millis(30));
    }
    // ... and after it the survey resumes by itself.
    wait_until("resume", 6, || survey_state(&rig) == "running");
}

#[test]
fn a_claim_or_a_lock_stops_the_survey_at_once_and_it_comes_back_after_them() {
    let rig = rig(0);
    rig.survey.start(config(Mode::Idle)).expect("start");
    wait_until("running", 5, || survey_state(&rig) == "running");
    rig.controller
        .claim_acquire(
            &ClaimAcquire {
                v: 1,
                id: "plugin-1".into(),
                center_hz: 1_090_000_000,
                sample_rate: Some(2_400_000),
            },
            Duration::from_secs(30),
        )
        .expect("claim");
    wait_until("waiting", 2, || survey_state(&rig) == "waiting");
    assert_eq!(waiting_for(&rig), "locked");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        rig.control.state().center_hz,
        1_090_000_000,
        "the claim's tuning is untouched"
    );
    rig.controller.claim_release("plugin-1");
    wait_until("resume", 8, || survey_state(&rig) == "running");
}

#[test]
fn viewers_hold_an_idle_survey_back_and_the_old_tuning_comes_back() {
    let rig = rig(0);
    rig.controller.survey_presence(1, 60_000);
    rig.survey.start(config(Mode::Idle)).expect("start");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(survey_state(&rig), "waiting");
    assert_eq!(waiting_for(&rig), "viewers");
    assert_eq!(rig.control.state().center_hz, 100_000_000, "never moved");
    rig.controller.survey_presence(0, 0);
    wait_until("running", 6, || survey_state(&rig) == "running");
    // A viewer arrives: the survey leaves and puts the tuning back.
    rig.controller.survey_presence(1, 60_000);
    wait_until("waiting", 2, || survey_state(&rig) == "waiting");
    wait_until("tuning restored", 2, || {
        let s = rig.control.state();
        s.center_hz == 100_000_000 && s.sample_rate == 1_024_000
    });
}

#[test]
fn stop_gives_the_device_back_and_restores_the_tuning() {
    let rig = rig(0);
    rig.survey.start(config(Mode::Dedicated)).expect("start");
    wait_until("running", 5, || survey_state(&rig) == "running");
    rig.survey.execute("stop", br#"{"v":1}"#).expect("stop");
    wait_until("off", 2, || survey_state(&rig) == "off");
    wait_until("tuning restored", 2, || {
        rig.control.state().center_hz == 100_000_000
    });
}

#[test]
fn malformed_commands_are_refused() {
    let rig = rig(0);
    assert!(rig.survey.execute("start", b"{}").is_err());
    assert!(
        rig.survey
            .execute("start", br#"{"v":1,"config":{"watch_dwell_s":1}}"#)
            .is_err()
    );
    assert!(rig.survey.execute("bogus", b"{}").is_err());
}

fn detection(freq_hz: u64, bw_hz: u32, occupancy: f32) -> Detection {
    Detection {
        freq_hz,
        bw_hz,
        lo_hz: freq_hz - u64::from(bw_hz) / 2,
        hi_hz: freq_hz + u64::from(bw_hz) / 2,
        peak_db: -45.0,
        level_db: -52.0,
        occupancy,
        flatness_db: 0.0,
        peakiness_db: 6.0,
        burst_db: 7.0,
        clipped: false,
    }
}

#[test]
fn only_signals_a_decoder_can_confirm_become_probe_candidates() {
    let found = [
        detection(466_075_000, 12_000, 0.1),
        // Broadcast FM: nothing to probe.
        detection(93_300_000, 190_000, 1.0),
        // Cut by the hop edge: its identity is unreliable.
        Detection {
            clipped: true,
            ..detection(466_300_000, 12_000, 0.1)
        },
    ];
    let memo = std::collections::HashMap::new();
    let c = candidates(&found, &memo, 1_000_000);
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].freq_hz, 466_075_000);
    assert_eq!(c[0].spec.class, "pocsag");

    // A probe of the channel a moment ago (synced or not) is not repeated at once ...
    let mut memo = std::collections::HashMap::new();
    memo.insert(466_075_000 / 25_000, (900_000, false));
    assert!(candidates(&found, &memo, 1_000_000).is_empty());
    // ... but a silent one is tried again after two hours, a confirmed one after a day.
    assert_eq!(
        candidates(&found, &memo, 900_000 + 2 * 3_600_000 + 1).len(),
        1
    );
    memo.insert(466_075_000 / 25_000, (900_000, true));
    assert!(candidates(&found, &memo, 900_000 + 2 * 3_600_000 + 1).is_empty());
    assert_eq!(
        candidates(&found, &memo, 900_000 + 24 * 3_600_000 + 1).len(),
        1
    );
}

#[test]
fn a_channel_is_on_air_when_it_stands_out_of_the_noise_of_this_frame() {
    let center = 466_000_000u64;
    let frame = |level: f32| {
        let mut db = vec![-90.0f32; BINS];
        // 466.075 MHz is bin (75 000 + 1 200 000) / 2 400 000 * 2048.
        let b = ((75_000.0 + 1_200_000.0) / 2_400_000.0 * BINS as f64) as usize;
        for v in &mut db[b - 4..=b + 4] {
            *v = level;
        }
        Frame {
            seq: 1,
            center_hz: center,
            sample_rate: RATE,
            db,
        }
    };
    assert!(on_air(&frame(-50.0), center, 466_075_000, 12_000, 8.0));
    assert!(!on_air(&frame(-90.0), center, 466_075_000, 12_000, 8.0));
    // Another tuning (the frame is from the previous hop) says nothing.
    assert!(!on_air(&frame(-50.0), center + 1, 466_075_000, 12_000, 8.0));
}

#[test]
fn a_long_dwell_confirms_a_pager_channel_with_the_decoder_and_reports_identity_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("superhet-survey-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let fake = dir.join("multimon-ng");
    std::fs::write(
        &fake,
        "#!/bin/sh\nhead -c 4000 >/dev/null\necho 'POCSAG1200: Address: 1234567  Function: 3  Alpha:   private text'\ncat >/dev/null\n",
    )
    .expect("script");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let tuning = ProbeTuning {
        after: Duration::from_secs(1),
        max_timebox_s: 3,
        tools: vec![(Tool::MultimonNg, fake)],
    };
    let rig = rig_with(0, 466_075_000, Some(Pager { tuning }));
    let cfg = Config {
        ranges: vec![Range {
            start_hz: 465_600_000,
            end_hz: 466_500_000,
            label: None,
            watch_dwell_s: Some(10),
        }],
        watch_dwell_s: 10,
        ..config(Mode::Dedicated)
    };
    rig.survey.start(cfg).expect("start");
    wait_until("a report carrying the probe", 40, || {
        rig.reports
            .lock()
            .expect("reports")
            .iter()
            .any(|r| !r.probes.is_empty())
    });
    let reports = rig.reports.lock().expect("reports");
    assert!(reports.iter().all(Report::is_sane));
    let probe = reports
        .iter()
        .flat_map(|r| &r.probes)
        .next()
        .expect("probe");
    assert!(probe.synced, "{probe:?}");
    assert_eq!(probe.class, "pocsag");
    assert!(
        probe.freq_hz.abs_diff(466_075_000) < 6_000,
        "{}",
        probe.freq_hz
    );
    assert!(
        probe.detail.contains("POCSAG 1200 baud"),
        "{}",
        probe.detail
    );
    let wire = serde_json::to_string(&*reports).expect("json");
    assert!(!wire.contains("private text") && !wire.contains("1234567"));
    drop(reports);
    let _ = std::fs::remove_dir_all(&dir);
}
