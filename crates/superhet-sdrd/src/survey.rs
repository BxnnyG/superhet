//! Band survey (`docs/band-survey.md`, ADR-0036): sweeps the tuning range of the device in hops
//! and reports where something transmits.
//!
//! It reuses the scanner's way of looking at the spectrum: the DSP thread offers the frames it
//! publishes anyway to the [`ScanProbe`]; nothing is decoded while no survey runs. Two phases:
//! a fast **discovery** sweep over every hop, then the **watch** phase that stays minutes per hop
//! and rotates for good (`superhet_survey::plan`). Findings leave as reports on
//! `sh.v1.dev.<dev>.survey.report`; the worker aggregates and classifies them.
//!
//! The survey never keeps a user from the device. It holds no lock (`controller/survey.rs`):
//! any user action, a lock, an exclusive claim, a viewer announced by the API or an open decoder
//! tap makes it give the device back at once (restoring the tuning unless the user retuned) and
//! wait until the device has been quiet for `resume_after_s` again.

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};
use superhet_survey::detect::{Accumulator, Detection, join_edge};
use superhet_survey::plan::{self, Hop, HopState};
use superhet_survey::report::{HopInfo, Phase, Report, VERSION};
use superhet_survey::{Config, Mode};

use crate::control::{CtlError, ErrorCode};
use crate::controller::{Busy, Controller, RetuneError};
use crate::scanner::ScanProbe;
use crate::tap::TapShared;

/// Receives the JSON of each report.
pub type ReportSink = Box<dyn Fn(Vec<u8>) + Send + Sync>;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(20);
const IDLE_TICK: Duration = Duration::from_millis(250);
/// Wait after a retune before frames count (tuner PLL and in-flight frames).
const SETTLE: Duration = Duration::from_millis(350);
/// A hop that delivers no frame this long after the retune is skipped.
const NO_FRAMES: Duration = Duration::from_secs(6);
const VIEW_EVERY: Duration = Duration::from_secs(1);
/// Joining a signal across hops allows this much slack, Hz.
const EDGE_SLACK_HZ: u64 = 3_000;

enum Command {
    Start(Box<Config>),
    Stop,
    /// Only answers with the state document.
    Status,
}

struct Message {
    command: Command,
    reply: Sender<Result<(), CtlError>>,
}

/// Handle to the survey thread.
pub struct Survey {
    tx: Sender<Message>,
    controller: Arc<Controller>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartWire {
    v: u8,
    config: Config,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlainWire {
    v: u8,
}

impl Survey {
    /// Start the survey thread.
    #[must_use]
    pub fn spawn(
        controller: Arc<Controller>,
        probe: Arc<ScanProbe>,
        taps: Arc<TapShared>,
        sink: ReportSink,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Message>();
        let ctx = Ctx {
            controller: Arc::clone(&controller),
            probe,
            decoders: Box::new(move || taps.len()),
            sink,
        };
        let spawned = std::thread::Builder::new()
            .name("sdrd-survey".into())
            .spawn(move || run(&ctx, &rx));
        if let Err(err) = spawned {
            tracing::error!(%err, "cannot start the survey thread");
        }
        Self { tx, controller }
    }

    /// Run `ctl.survey.<name>` and return the new state document.
    ///
    /// Blocking; call it from a blocking thread.
    ///
    /// # Errors
    /// `invalid` for a bad request.
    pub fn execute(&self, name: &str, payload: &[u8]) -> Result<Arc<str>, CtlError> {
        let command = parse(name, payload)?;
        self.send(command)?;
        self.controller
            .latest()
            .ok_or_else(|| CtlError::new(ErrorCode::Device, "state not available yet"))
    }

    /// Start a survey with a configuration the tests built directly.
    ///
    /// # Errors
    /// `device` when the thread is gone.
    #[cfg(test)]
    pub fn start(&self, config: Config) -> Result<(), CtlError> {
        self.send(Command::Start(Box::new(config)))
    }

    fn send(&self, command: Command) -> Result<(), CtlError> {
        let (reply, answer) = mpsc::channel();
        self.tx
            .send(Message { command, reply })
            .map_err(|_| CtlError::new(ErrorCode::Device, "survey is not running"))?;
        match answer.recv_timeout(COMMAND_TIMEOUT) {
            Ok(result) => result,
            Err(_) => Err(CtlError::new(
                ErrorCode::Device,
                "the survey did not answer in time",
            )),
        }
    }
}

fn parse(name: &str, payload: &[u8]) -> Result<Command, CtlError> {
    match name {
        "start" => {
            let wire: StartWire = serde_json::from_slice(payload)
                .map_err(|e| CtlError::invalid(format!("malformed request: {e}")))?;
            if wire.v != 1 {
                return Err(CtlError::invalid("unsupported protocol version"));
            }
            wire.config.validate().map_err(CtlError::invalid)?;
            Ok(Command::Start(Box::new(wire.config)))
        }
        "stop" | "status" => {
            if !payload.iter().all(u8::is_ascii_whitespace) {
                let wire: PlainWire = serde_json::from_slice(payload)
                    .map_err(|e| CtlError::invalid(format!("malformed request: {e}")))?;
                if wire.v != 1 {
                    return Err(CtlError::invalid("unsupported protocol version"));
                }
            }
            Ok(if name == "stop" {
                Command::Stop
            } else {
                Command::Status
            })
        }
        other => Err(CtlError::invalid(format!(
            "unknown survey command {other:?}"
        ))),
    }
}

struct Ctx {
    controller: Arc<Controller>,
    probe: Arc<ScanProbe>,
    decoders: Box<dyn Fn() -> usize + Send>,
    sink: ReportSink,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The hop being observed.
struct Run {
    idx: usize,
    phase: Phase,
    acc: Option<Accumulator>,
    settle_until: Instant,
    seq_floor: u64,
    retuned_at: Instant,
    /// Start of the dwell clock (first accepted frame).
    first_frame: Option<Instant>,
    /// Start of the current report interval.
    interval_start: Option<Instant>,
}

struct Session {
    cfg: Config,
    hops: Vec<Hop>,
    states: Vec<HopState>,
    phase: Phase,
    disc_next: usize,
    run: Option<Run>,
    /// Holding the device (otherwise waiting for it to become free).
    holding: bool,
    restore: Option<(u64, u32)>,
    waiting: Option<&'static str>,
    held_edge: Option<(usize, Detection)>,
    seen_seq: u64,
    started_ms: u64,
    last_view: Value,
    last_view_at: Instant,
    last_key: (bool, Option<&'static str>, Phase, Option<usize>),
}

fn run(ctx: &Ctx, rx: &mpsc::Receiver<Message>) {
    let mut session: Option<Session> = None;
    loop {
        let wait = if session.is_some() { TICK } else { IDLE_TICK };
        match rx.recv_timeout(wait) {
            Ok(Message { command, reply }) => {
                let result = handle(ctx, &mut session, command);
                let _ = reply.send(result);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Some(s) = session.as_mut() {
            step(ctx, s);
        }
    }
    if let Some(mut s) = session.take() {
        release(ctx, &mut s);
    }
}

fn handle(ctx: &Ctx, session: &mut Option<Session>, command: Command) -> Result<(), CtlError> {
    match command {
        Command::Start(cfg) => {
            if let Some(mut old) = session.take() {
                release(ctx, &mut old);
            }
            let hops = plan::plan_hops(&cfg);
            if hops.is_empty() {
                return Err(CtlError::invalid("the ranges leave nothing to sweep"));
            }
            let now = Instant::now();
            let s = Session {
                states: vec![HopState::default(); hops.len()],
                hops,
                cfg: *cfg,
                phase: Phase::Discovery,
                disc_next: 0,
                run: None,
                holding: false,
                restore: None,
                waiting: Some("starting"),
                held_edge: None,
                seen_seq: 0,
                started_ms: unix_ms(),
                last_view: Value::Null,
                last_view_at: now,
                last_key: (false, None, Phase::Discovery, None),
            };
            tracing::info!(hops = s.hops.len(), "survey started");
            *session = Some(s);
            if let Some(s) = session.as_mut() {
                publish(ctx, s, true);
            }
            Ok(())
        }
        Command::Stop => {
            if let Some(mut s) = session.take() {
                release(ctx, &mut s);
                tracing::info!("survey stopped");
            }
            ctx.controller.survey_publish(Some(json!({"state": "off"})));
            Ok(())
        }
        Command::Status => Ok(()),
    }
}

/// Give the device back (restoring the tuning unless a user retuned).
fn release(ctx: &Ctx, s: &mut Session) {
    if s.holding {
        flush(ctx, s);
        ctx.probe.set_survey(false);
        ctx.controller.survey_end(s.restore.take());
        s.holding = false;
    }
    s.run = None;
}

/// Report what the current hop showed so far (a yield must not lose the observation).
fn flush(ctx: &Ctx, s: &mut Session) {
    if let Some(run) = s.run.take() {
        emit(ctx, s, &run);
    }
}

fn step(ctx: &Ctx, s: &mut Session) {
    let dedicated = s.cfg.mode == Mode::Dedicated;
    let busy = ctx.controller.survey_busy(
        dedicated,
        (ctx.decoders)(),
        u64::from(s.cfg.resume_after_s) * 1000,
    );
    if s.holding && (ctx.controller.survey_yielded() || busy.is_some()) {
        let reason = busy.map_or("user", Busy::name);
        tracing::info!(reason, "survey yields the device");
        release(ctx, s);
        s.waiting = Some(reason);
    } else if !s.holding {
        s.waiting = busy.map(Busy::name);
        if busy.is_none() {
            begin(ctx, s);
        }
    }
    if s.holding {
        advance(ctx, s);
    }
    publish(ctx, s, false);
}

fn begin(ctx: &Ctx, s: &mut Session) {
    match ctx.controller.survey_begin() {
        Ok(b) => {
            s.restore = Some((b.center_hz, b.sample_rate));
            s.holding = true;
            s.waiting = None;
            s.seen_seq = 0;
            ctx.probe.set_survey(true);
        }
        Err(err) => {
            s.waiting = Some("locked");
            tracing::debug!(error = %err.message, "survey cannot take the device yet");
        }
    }
}

/// Pick the next hop and tune to it; returns `false` when the survey must yield.
fn next_hop(ctx: &Ctx, s: &mut Session) -> bool {
    let now_ms = unix_ms();
    let idx = if s.phase == Phase::Discovery {
        if s.disc_next >= s.hops.len() {
            s.phase = Phase::Watch;
            tracing::info!("survey discovery sweep finished, watching");
            return true;
        }
        let i = s.disc_next;
        s.disc_next += 1;
        i
    } else {
        match plan::pick_watch(&s.states, now_ms, s.cfg.activity_boost) {
            Some(i) => i,
            None => return true,
        }
    };
    let hop = &s.hops[idx];
    match ctx
        .controller
        .survey_retune(hop.center_hz, s.cfg.sample_rate)
    {
        Ok(()) => {}
        Err(RetuneError::Yielded) => return false,
        Err(RetuneError::Device(err)) => {
            tracing::warn!(center_hz = hop.center_hz, error = %err.message, "survey: hop skipped");
            if s.phase == Phase::Watch {
                s.states[idx].last_watched_ms = Some(now_ms);
            }
            // A device that refuses the sample rate: fall back to what it runs at.
            if let Some((_, rate)) = s.restore
                && rate != s.cfg.sample_rate
                && s.disc_next <= 1
            {
                s.cfg.sample_rate = rate;
                s.hops = plan::plan_hops(&s.cfg);
                s.states = vec![HopState::default(); s.hops.len()];
                s.disc_next = 0;
            }
            return true;
        }
    }
    let now = Instant::now();
    s.run = Some(Run {
        idx,
        phase: s.phase,
        acc: None,
        settle_until: now + SETTLE,
        seq_floor: ctx.probe.seq(),
        retuned_at: now,
        first_frame: None,
        interval_start: None,
    });
    true
}

fn dwell_of(s: &Session, run: &Run) -> Duration {
    match run.phase {
        Phase::Discovery => Duration::from_millis(u64::from(s.cfg.discovery_dwell_ms)),
        Phase::Watch => Duration::from_secs(u64::from(s.hops[run.idx].watch_dwell_s)),
    }
}

fn advance(ctx: &Ctx, s: &mut Session) {
    if s.run.is_none() && !next_hop(ctx, s) {
        return; // the next tick sees the yield flag
    }
    let Some(mut run) = s.run.take() else {
        return;
    };
    let now = Instant::now();
    if let Some(frame) = ctx.probe.take_new(s.seen_seq) {
        s.seen_seq = frame.seq;
        let hop = &s.hops[run.idx];
        if frame.seq > run.seq_floor
            && now >= run.settle_until
            && frame.center_hz == hop.center_hz
            && frame.sample_rate == s.cfg.sample_rate
        {
            let acc = run.acc.get_or_insert_with(|| {
                Accumulator::new(
                    hop.center_hz,
                    frame.sample_rate,
                    frame.db.len(),
                    s.cfg.threshold_db,
                )
            });
            if acc.push(&frame.db) {
                run.first_frame.get_or_insert(now);
                run.interval_start.get_or_insert(now);
            }
        }
    }
    let dwell = dwell_of(s, &run);
    if let Some(first) = run.first_frame {
        let report_every = Duration::from_secs(u64::from(s.cfg.report_every_s));
        if now.duration_since(first) >= dwell {
            emit(ctx, s, &run);
            return;
        }
        if run.phase == Phase::Watch
            && run
                .interval_start
                .is_some_and(|t| now.duration_since(t) >= report_every)
        {
            emit_interval(ctx, s, &mut run);
        }
    } else if now.duration_since(run.retuned_at) >= NO_FRAMES {
        tracing::warn!(idx = run.idx, "survey: no frames from the hop, skipped");
        if run.phase == Phase::Watch {
            s.states[run.idx].last_watched_ms = Some(unix_ms());
        }
        return;
    }
    s.run = Some(run);
}

/// Report the interval so far and start a fresh accumulator for the rest of the dwell.
fn emit_interval(ctx: &Ctx, s: &mut Session, run: &mut Run) {
    publish_report(ctx, s, run, false);
    run.acc = None;
    run.interval_start = Some(Instant::now());
}

/// The hop's observation is over: report it and move on.
fn emit(ctx: &Ctx, s: &mut Session, run: &Run) {
    publish_report(ctx, s, run, true);
}

fn publish_report(ctx: &Ctx, s: &mut Session, run: &Run, last: bool) {
    let (Some(acc), Some(since)) = (run.acc.as_ref(), run.interval_start) else {
        if last && run.phase == Phase::Watch {
            s.states[run.idx].last_watched_ms = Some(unix_ms());
        }
        return;
    };
    let hop = s.hops[run.idx].clone();
    let result = acc.finish(s.cfg.min_hits, &s.cfg.exclusions);
    let observed_s = Instant::now().duration_since(since).as_secs_f32();
    let now_ms = unix_ms();
    let mut detections = result.detections;
    if run.phase == Phase::Discovery {
        detections = join_across_hops(s, run.idx, &hop, detections);
    }
    s.states[run.idx].observe(
        detections.len(),
        f64::from(observed_s),
        now_ms,
        run.phase == Phase::Watch,
    );
    let report = Report {
        v: VERSION,
        ts_ms: now_ms,
        phase: run.phase,
        hop: HopInfo {
            center_hz: hop.center_hz,
            lo_hz: hop.lo_hz,
            hi_hz: hop.hi_hz,
        },
        observed_s,
        frames: result.frames,
        floor_db: result.floor_db,
        detections,
    };
    match serde_json::to_vec(&report) {
        Ok(bytes) => (ctx.sink)(bytes),
        Err(err) => tracing::warn!(%err, "survey report not encodable"),
    }
}

/// Join a signal cut by the hop edge with its other half from the neighbouring hop (discovery
/// visits hops in order, so the neighbour is the next one). The upper half is held back until
/// the next hop was seen.
fn join_across_hops(
    s: &mut Session,
    idx: usize,
    hop: &Hop,
    mut detections: Vec<Detection>,
) -> Vec<Detection> {
    let held = s.held_edge.take();
    if let Some((prev_idx, prev)) = held {
        let contiguous = prev_idx + 1 == idx && !hop.run_start;
        let mate = contiguous
            .then(|| {
                detections
                    .iter()
                    .position(|d| d.clipped && d.lo_hz <= hop.lo_hz + EDGE_SLACK_HZ)
            })
            .flatten();
        match mate.and_then(|m| join_edge(&prev, &detections[m]).map(|j| (m, j))) {
            Some((m, joined)) => detections[m] = joined,
            None => detections.push(prev),
        }
    }
    if let Some(i) = detections
        .iter()
        .position(|d| d.clipped && d.hi_hz + EDGE_SLACK_HZ >= hop.hi_hz)
    {
        let d = detections.remove(i);
        s.held_edge = Some((idx, d));
    }
    detections.sort_by_key(|d| d.freq_hz);
    detections
}

fn publish(ctx: &Ctx, s: &mut Session, force: bool) {
    let key = (s.holding, s.waiting, s.phase, s.run.as_ref().map(|r| r.idx));
    let changed = key != s.last_key;
    if !force && !changed && s.last_view_at.elapsed() < VIEW_EVERY {
        return;
    }
    s.last_key = key;
    s.last_view_at = Instant::now();
    let view = view(s);
    if view != s.last_view {
        ctx.controller.survey_publish(Some(view.clone()));
        s.last_view = view;
    }
}

fn view(s: &Session) -> Value {
    let state = if s.holding { "running" } else { "waiting" };
    let mut v = json!({
        "state": state,
        "phase": s.phase,
        "hops": s.hops.len(),
        "started_ms": s.started_ms,
        "mode": s.cfg.mode,
        "discovery_estimate_s": plan::discovery_estimate_s(&s.hops, &s.cfg).round(),
        "cycle_estimate_s": plan::cycle_estimate_s(&s.hops).round(),
        "watch_dwell_s": s.cfg.watch_dwell_s,
        "discovery_done": s.disc_next,
    });
    if let Some(reason) = s.waiting.filter(|_| !s.holding) {
        v["waiting_for"] = json!(reason);
    }
    if let Some(run) = &s.run {
        let hop = &s.hops[run.idx];
        let dwell = dwell_of(s, run);
        v["hop"] = json!({
            "index": run.idx,
            "center_hz": hop.center_hz,
            "lo_hz": hop.lo_hz,
            "hi_hz": hop.hi_hz,
            "dwell_s": dwell.as_secs(),
            "elapsed_s": run.first_frame.map_or(0, |t| t.elapsed().as_secs()),
        });
    }
    v
}

#[cfg(test)]
mod tests;
