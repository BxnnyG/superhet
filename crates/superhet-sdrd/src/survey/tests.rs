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

use super::{ReportSink, Survey};
use crate::controller::Controller;
use crate::scanner::ScanProbe;
use crate::tap::TapShared;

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
    let survey = Survey::spawn(Arc::clone(&controller), Arc::clone(&probe), taps, sink);
    // The "pipeline": a frame at the current tuning every 20 ms, with a transmitter at TX_HZ.
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (probe, control, stop) = (probe, Arc::clone(&control), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut n = 0u64;
            while !stop.load(Ordering::Acquire) {
                let s = control.state();
                let mut db: Vec<f32> = (0..BINS)
                    .map(|i| -90.0 + ((i as u64 * 31 + n * 17) % 7) as f32 * 0.2)
                    .collect();
                let offset = TX_HZ as f64 - s.center_hz as f64 + f64::from(s.sample_rate) / 2.0;
                let bin = offset / f64::from(s.sample_rate) * BINS as f64;
                if bin >= 0.0 && bin < BINS as f64 {
                    let b = bin as usize;
                    for v in &mut db[b.saturating_sub(2)..=(b + 2).min(BINS - 1)] {
                        *v = -50.0;
                    }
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
