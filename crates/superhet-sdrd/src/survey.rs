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

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};
use superhet_survey::detect::{Accumulator, Detection, join_edge};
use superhet_survey::plan::{self, Hop, HopState};
use superhet_survey::probe::{Outcome as ProbeOutcome, Spec as ProbeSpec, spec_for};
use superhet_survey::report::{HopInfo, Phase, Report, VERSION};
use superhet_survey::{Config, Features, Mode, classify};

use crate::control::{CtlError, ErrorCode};
use crate::controller::{Busy, Controller, RetuneError};
use crate::scanner::ScanProbe;
use crate::scanner::plan::Frame;
use crate::tap::TapShared;
use probe::Prober;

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
        Self::spawn_tuned(controller, probe, taps, sink, ProbeTuning::default())
    }

    /// [`Self::spawn`] with the probe parameters set (tests shorten the time boxes and name fake
    /// decoders).
    #[must_use]
    pub fn spawn_tuned(
        controller: Arc<Controller>,
        probe: Arc<ScanProbe>,
        taps: Arc<TapShared>,
        sink: ReportSink,
        tuning: ProbeTuning,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Message>();
        let ctx = Ctx {
            controller: Arc::clone(&controller),
            probe,
            decoders: {
                let taps = Arc::clone(&taps);
                Box::new(move || taps.len())
            },
            taps,
            tuning,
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
    /// Where the decoder probes get their IQ (`probe.rs`).
    taps: Arc<TapShared>,
    tuning: ProbeTuning,
    sink: ReportSink,
}

/// Probe parameters that production never changes.
#[derive(Debug, Clone)]
pub struct ProbeTuning {
    /// A long dwell starts looking for candidates after this long (the first frames settle the
    /// noise floor and show which channels are busy).
    pub after: Duration,
    /// Cap of every probe's time box, seconds.
    pub max_timebox_s: u32,
    /// Decoder locations that replace the lookup (fake decoders in tests).
    pub tools: Vec<(superhet_survey::probe::Tool, std::path::PathBuf)>,
}

impl Default for ProbeTuning {
    fn default() -> Self {
        Self {
            after: Duration::from_secs(10),
            max_timebox_s: superhet_survey::probe::MAX_TIMEBOX_S,
            tools: Vec::new(),
        }
    }
}
/// At most this many probes per dwell.
const PROBES_PER_DWELL: u8 = 4;
/// Leave this much of the dwell after a probe's time box.
const PROBE_MARGIN: Duration = Duration::from_secs(3);
/// A channel confirmed by a probe is not probed again for this long, one that was silent for less.
const PROBE_RECHECK_SYNCED_MS: u64 = 24 * 3_600_000;
const PROBE_RECHECK_SILENT_MS: u64 = 2 * 3_600_000;
/// Channels at or above this occupancy are probed without waiting for a transmission.
const PROBE_STEADY: f32 = 0.6;

/// A channel a probe may confirm.
#[derive(Debug, Clone, PartialEq)]
struct Candidate {
    freq_hz: u64,
    bw_hz: u32,
    occupancy: f32,
    spec: ProbeSpec,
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
    /// Probe candidates of this dwell, best first.
    probe_queue: Vec<Candidate>,
    /// The candidates were collected.
    probes_scanned: bool,
    probes_started: u8,
}

struct Session {
    cfg: Config,
    hops: Vec<Hop>,
    states: Vec<HopState>,
    phase: Phase,
    disc_next: usize,
    /// Watch rounds: when the current one began (unix ms), its number (0 = still discovering)
    /// and when the one before it began.
    pass_started_ms: u64,
    pass_no: u32,
    prev_pass_started_ms: Option<u64>,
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
    prober: Prober,
    /// Finished probes waiting for the next report.
    pending_probes: Vec<ProbeOutcome>,
    /// When a frequency (25 kHz raster) was last probed and whether it synced.
    probe_memo: HashMap<u64, (u64, bool)>,
    /// The newest spectrum frame seen (tells whether a channel transmits right now).
    last_frame: Option<Arc<Frame>>,
}

/// A scratch directory this old belongs to no running probe.
const STALE_SCRATCH: Duration = Duration::from_secs(300);

fn run(ctx: &Ctx, rx: &mpsc::Receiver<Message>) {
    probe::remove_stale_scratch(&std::env::temp_dir(), STALE_SCRATCH);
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
                pass_started_ms: 0,
                pass_no: 0,
                prev_pass_started_ms: None,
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
                prober: Prober::new(Arc::clone(&ctx.taps), &ctx.tuning.tools),
                pending_probes: Vec::new(),
                probe_memo: HashMap::new(),
                last_frame: None,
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
    s.prober.cancel();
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
        emit(ctx, s, &run, false);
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
    // A probe belongs to the hop it started on.
    s.prober.cancel();
    let now_ms = unix_ms();
    let idx = if s.phase == Phase::Discovery {
        if s.disc_next >= s.hops.len() {
            s.phase = Phase::Watch;
            s.pass_no = 1;
            s.pass_started_ms = now_ms;
            tracing::info!("survey discovery sweep finished, watching");
            return true;
        }
        let i = s.disc_next;
        s.disc_next += 1;
        i
    } else {
        // A round is over when every hop was long-dwelled once since it began.
        let round = plan::watch_progress(&s.hops, &s.states, s.pass_started_ms, None);
        if round.done >= round.total {
            s.prev_pass_started_ms = Some(s.pass_started_ms);
            s.pass_started_ms = now_ms;
            s.pass_no += 1;
        }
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
        probe_queue: Vec::new(),
        probes_scanned: false,
        probes_started: 0,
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
    if let Some(done) = s.prober.poll() {
        note_probe(s, done);
    }
    if let Some(frame) = ctx.probe.take_new(s.seen_seq) {
        s.seen_seq = frame.seq;
        s.last_frame = Some(Arc::clone(&frame));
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
    if run.phase == Phase::Watch && s.cfg.probes {
        probe_step(&ctx.tuning, s, &mut run, now, dwell);
    }
    if let Some(first) = run.first_frame {
        let report_every = Duration::from_secs(u64::from(s.cfg.report_every_s));
        if now.duration_since(first) >= dwell {
            emit(ctx, s, &run, true);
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
    publish_report(ctx, s, run, false, false);
    run.acc = None;
    run.interval_start = Some(Instant::now());
}

/// The hop's observation is over: report it and move on.
fn emit(ctx: &Ctx, s: &mut Session, run: &Run, full: bool) {
    publish_report(ctx, s, run, true, full);
}

fn publish_report(ctx: &Ctx, s: &mut Session, run: &Run, last: bool, full: bool) {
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
        full,
        observed_s,
        frames: result.frames,
        floor_db: result.floor_db,
        detections,
        probes: std::mem::take(&mut s.pending_probes),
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
    v["pass"] = pass_view(s);
    if let Some(info) = s.prober.info() {
        v["probe"] = json!({
            "freq_hz": info.freq_hz,
            "tool": info.tool.program(),
            "elapsed_s": info.elapsed_s,
        });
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

/// Where the current pass stands: hops done, time left, and when it should finish. The hop being
/// observed counts in full in the remaining time, less what it already got.
fn pass_view(s: &Session) -> Value {
    let (kind, number, progress) = if s.phase == Phase::Discovery {
        (
            "discovery",
            0,
            plan::discovery_progress(&s.hops, &s.cfg, s.disc_next),
        )
    } else {
        (
            "watch",
            s.pass_no,
            // The hop in progress is not done, even after its interval reports.
            plan::watch_progress(
                &s.hops,
                &s.states,
                s.pass_started_ms,
                s.run.as_ref().map(|r| r.idx),
            ),
        )
    };
    let elapsed = s
        .run
        .as_ref()
        .and_then(|r| r.first_frame)
        .map_or(0.0, |t| t.elapsed().as_secs_f64());
    // The hop under observation is counted as not done; the discovery counter already moved on.
    let in_progress = s.run.is_some() && s.phase == Phase::Watch;
    let remaining = (progress.remaining_s - if in_progress { elapsed } else { 0.0 }).max(0.0);
    let waiting = !s.holding;
    json!({
        "kind": kind,
        "number": number,
        "done": progress.done,
        "total": progress.total,
        "remaining_s": remaining.round(),
        // Unknown while the survey waits for the device: the time left depends on when it comes.
        "eta_ms": (!waiting).then(|| unix_ms() + (remaining * 1000.0) as u64),
        "started_ms": (kind == "watch").then_some(s.pass_started_ms),
        "previous_started_ms": s.prev_pass_started_ms,
    })
}

/// Remember a finished probe and queue it for the next report.
fn note_probe(s: &mut Session, done: ProbeOutcome) {
    tracing::info!(
        freq_hz = done.freq_hz,
        class = %done.class,
        synced = done.synced,
        frames = done.frames,
        "survey probe finished"
    );
    s.probe_memo
        .insert(done.freq_hz / 25_000, (unix_ms(), done.synced));
    if s.pending_probes.len() < 32 {
        s.pending_probes.push(done);
    }
}

/// Collect candidates once, then start the next one that is on air (one probe at a time).
fn probe_step(tuning: &ProbeTuning, s: &mut Session, run: &mut Run, now: Instant, dwell: Duration) {
    let Some(first) = run.first_frame else {
        return;
    };
    let elapsed = now.duration_since(first);
    if !run.probes_scanned && elapsed >= tuning.after {
        run.probes_scanned = true;
        if let Some(acc) = run.acc.as_ref() {
            let found = acc.finish(s.cfg.min_hits, &s.cfg.exclusions).detections;
            run.probe_queue = candidates(&found, &s.probe_memo, unix_ms());
            for c in &mut run.probe_queue {
                c.spec.timebox_s = c.spec.timebox_s.min(tuning.max_timebox_s);
            }
            run.probe_queue
                .retain(|c| s.prober.tool_path(c.spec.tool).is_some());
        }
    }
    if s.prober.busy() || run.probe_queue.is_empty() || run.probes_started >= PROBES_PER_DWELL {
        return;
    }
    let left = dwell.saturating_sub(elapsed);
    let hop_center = s.hops[run.idx].center_hz;
    let threshold = s.cfg.threshold_db;
    let frame = s.last_frame.clone();
    // A probe that no longer fits into the dwell is dropped, not started late.
    run.probe_queue
        .retain(|c| left > Duration::from_secs(u64::from(c.spec.timebox_s)) + PROBE_MARGIN);
    let ready = run.probe_queue.iter().position(|c| {
        c.occupancy >= PROBE_STEADY
            || frame
                .as_deref()
                .is_some_and(|f| on_air(f, hop_center, c.freq_hz, c.bw_hz, threshold))
    });
    if let Some(i) = ready {
        let c = run.probe_queue.remove(i);
        if s.prober.start(hop_center, c.freq_hz, c.spec) {
            run.probes_started += 1;
            tracing::info!(
                freq_hz = c.freq_hz,
                tool = c.spec.tool.program(),
                "survey probe started"
            );
        }
    }
}

/// The detections a probe could confirm: the classification (or its first alternative) names a
/// protocol a decoder knows, the signal is not cut by the hop edge and it was not probed lately.
/// Busiest first.
fn candidates(
    found: &[Detection],
    memo: &HashMap<u64, (u64, bool)>,
    now_ms: u64,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for d in found.iter().filter(|d| !d.clipped) {
        let c = classify(&Features {
            freq_hz: d.freq_hz,
            bw_hz: d.bw_hz,
            flatness_db: d.flatness_db,
            peakiness_db: d.peakiness_db,
            burst_db: d.burst_db,
            occupancy: d.occupancy,
            clipped: false,
        });
        let spec = std::iter::once(c.class.as_str())
            .chain(c.alternatives.iter().map(|(a, _)| a.as_str()))
            .find_map(spec_for);
        let Some(spec) = spec else {
            continue;
        };
        let recent = memo.get(&(d.freq_hz / 25_000)).is_some_and(|(at, synced)| {
            let wait = if *synced {
                PROBE_RECHECK_SYNCED_MS
            } else {
                PROBE_RECHECK_SILENT_MS
            };
            now_ms.saturating_sub(*at) < wait
        });
        if !recent && !out.iter().any(|o| o.freq_hz.abs_diff(d.freq_hz) < 12_500) {
            out.push(Candidate {
                freq_hz: d.freq_hz,
                bw_hz: d.bw_hz,
                occupancy: d.occupancy,
                spec,
            });
        }
    }
    out.sort_by(|a, b| b.occupancy.total_cmp(&a.occupancy));
    out
}

/// Whether the channel transmits in this frame: its strongest bin is `threshold_db` above the
/// frame's noise floor (20th percentile, like the detector).
fn on_air(frame: &Frame, center_hz: u64, freq_hz: u64, bw_hz: u32, threshold_db: f32) -> bool {
    let n = frame.db.len();
    if n < 8 || frame.center_hz != center_hz {
        return false;
    }
    let rate = f64::from(frame.sample_rate);
    let pos = (freq_hz as f64 - (center_hz as f64 - rate / 2.0)) / rate * n as f64;
    let half = (f64::from(bw_hz) / 2.0 / rate * n as f64).max(1.0);
    let (lo, hi) = (
        (pos - half).floor().max(0.0) as usize,
        (pos + half).ceil() as usize,
    );
    let peak = frame.db[lo.min(n - 1)..=hi.min(n - 1)]
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let mut sorted = frame.db.clone();
    sorted.sort_by(f32::total_cmp);
    peak >= sorted[n / 5] + threshold_db
}

pub(crate) mod probe;
#[cfg(test)]
mod tests;
