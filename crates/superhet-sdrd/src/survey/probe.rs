//! Decoder sync probes of the band survey (ADR-0036, `docs/band-survey.md`).
//!
//! During a long dwell a channel whose prior or shape suggests a decodable protocol is handed to
//! the matching decoder for a few seconds, to turn "probably POCSAG" into "POCSAG, 1200 baud".
//!
//! * The VFO thread (`audio.rs`) offers every IQ block to [`ProbeFeed`]. While a probe runs, the
//!   feed mixes the channel to baseband, demodulates it like a VFO would and converts it to what
//!   the decoder reads (the same converter the plugin taps use). It never blocks: when the probe
//!   thread lags, chunks are dropped.
//! * The probe thread ([`Prober`]) starts the decoder at low priority, writes the samples to its
//!   stdin, looks at the first characters of each output line (`superhet_survey::probe`) and kills
//!   the decoder when the time box is over. **Only protocol identity and counts are kept.**
//!   Lines are classified and dropped; TETRA datagrams are reduced to the cell identity.
//!
//! At most one probe runs at a time (the survey thread owns the [`Prober`]), its time box is
//! 20 s, and it ends at once when the survey yields or retunes: the feed drops the sending end,
//! the thread sees the closed channel, kills the decoder and exits. A yield never waits for it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use superhet_bus::tap::{TapFormat, TapKind, TapOpen};
use superhet_device::{Complex32, IqBlock};
use superhet_dsp::{Channel, ChannelConfig, Mode, OUTPUT_RATE};
use superhet_plugin_adapters::tetra::phy::{Demod, parse_cf32};
use superhet_plugin_adapters::tetra::tetmon::{Message, parse_datagram};
use superhet_survey::probe::{
    BasebandFormat, DIREWOLF_CONF, Input, Outcome, Spec, Tally, Tool, arg_sets, parse_line,
    tetra_ident,
};

use crate::tap::{TapShared, TapStream};

/// Chunks waiting for the decoder (20 ms each, about 5 s).
const QUEUE_CHUNKS: usize = 256;
/// A probe that found something stops this long after the first sighting.
const GRACE_AFTER_SYNC: Duration = Duration::from_secs(4);
/// ... or after this many sightings.
const ENOUGH_FRAMES: u32 = 6;
/// Decoders run with this `nice` value so a probe never competes with the DSP threads.
const NICE: &str = "15";
/// Chunks waiting for one decoder's writer thread. A decoder that stops reading its input gets
/// chunks dropped instead of stalling the probe, whose time box must hold regardless.
const WRITER_QUEUE: usize = 64;
/// Longest output line that is looked at; the rest of a longer line is skipped unread, so a
/// decoder printing without line breaks cannot grow the probe's memory.
const MAX_LINE: u64 = 4096;

/// A probe the feed serves.
struct Job {
    center_hz: u64,
    freq_hz: u64,
    spec: Spec,
    tx: SyncSender<Vec<u8>>,
    cancel: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

struct Active {
    job: Job,
    epoch: Option<u64>,
    channel: Option<Channel>,
    stream: TapStream,
    audio: Vec<f32>,
}

/// The in-process IQ consumer behind the probes; lives in [`TapShared`] so the VFO thread finds
/// it next to the plugin taps.
#[derive(Default)]
pub struct ProbeFeed {
    state: Mutex<Option<Active>>,
}

fn stream_for(spec: &Spec) -> TapStream {
    let (kind, rate, format) = match spec.input {
        Input::Audio { rate } => (TapKind::Audio, rate, TapFormat::S16le),
        Input::Baseband { rate, format } => (
            TapKind::Iq,
            rate,
            match format {
                BasebandFormat::Cf32 => TapFormat::Cf32,
                BasebandFormat::Cu8 => TapFormat::Cu8,
            },
        ),
    };
    TapStream::new(TapOpen {
        v: superhet_bus::tap::VERSION,
        id: "survey-probe".into(),
        kind,
        vfo: None,
        rate,
        format,
        center_hz: None,
    })
}

impl ProbeFeed {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Active>> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn start(&self, job: Job) {
        let stream = stream_for(&job.spec);
        *self.lock() = Some(Active {
            job,
            epoch: None,
            channel: None,
            stream,
            audio: Vec::new(),
        });
    }

    /// Stop serving the current probe (its receiver sees the channel close).
    pub fn stop(&self) {
        *self.lock() = None;
    }

    /// Offer one IQ block (VFO thread; never blocks beyond the uncontended lock).
    pub fn push(&self, block: &IqBlock) {
        let mut guard = self.lock();
        let Some(active) = guard.as_mut() else {
            return;
        };
        let job = &active.job;
        let moved = active.epoch.is_some_and(|e| e != block.tuning_epoch);
        if job.cancel.load(Ordering::Acquire) || block.center_hz != job.center_hz || moved {
            *guard = None;
            return;
        }
        active.epoch = Some(block.tuning_epoch);
        if active.channel.is_none() {
            let config = ChannelConfig {
                input_rate: block.sample_rate,
                offset_hz: job.freq_hz as f64 - block.center_hz as f64,
                mode: Mode::nfm(),
                bandwidth_hz: Some(job.spec.bandwidth_hz),
                squelch_dbfs: None,
            };
            match Channel::new(config) {
                Ok(mut channel) => {
                    channel.set_iq_capture(matches!(job.spec.input, Input::Baseband { .. }));
                    active.channel = Some(channel);
                }
                Err(err) => {
                    tracing::debug!(%err, freq_hz = job.freq_hz, "probe channel not realisable");
                    job.failed.store(true, Ordering::Release);
                    *guard = None;
                    return;
                }
            }
        }
        let Some(channel) = active.channel.as_mut() else {
            return;
        };
        active.audio.clear();
        channel.process(&block.samples, &mut active.audio);
        let tx = &active.job.tx;
        let mut sink = |_: &str, bytes: Vec<u8>| match tx.try_send(bytes) {
            Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        };
        match active.job.spec.input {
            Input::Audio { .. } => {
                active
                    .stream
                    .push_audio(&active.audio, f64::from(OUTPUT_RATE), &mut sink);
            }
            Input::Baseband { .. } => {
                active
                    .stream
                    .push_iq(channel.captured_iq(), channel.channel_rate(), &mut sink);
            }
        }
    }
}

/// Where a tool is: its path variable (a file or a directory holding it), then `PATH`. A tool
/// that needs an opt-in is only found through its variable.
#[must_use]
pub fn locate(tool: Tool) -> Option<PathBuf> {
    let program = tool.program();
    if let Some(given) = tool
        .path_env()
        .and_then(|name| std::env::var(name).ok())
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
    {
        let given = PathBuf::from(given);
        let file = if given.is_dir() {
            given.join(program)
        } else {
            given
        };
        if file.is_file() {
            return Some(file);
        }
    }
    if tool.needs_opt_in() {
        return None;
    }
    find_on_path(program)
}

fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

struct Running {
    handle: JoinHandle<Option<Outcome>>,
    cancel: Arc<AtomicBool>,
    freq_hz: u64,
    tool: Tool,
    since: Instant,
}

/// What the survey thread knows about the probe in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// Frequency probed, Hz.
    pub freq_hz: u64,
    /// Decoder used.
    pub tool: Tool,
    /// Seconds since it started.
    pub elapsed_s: u64,
}

/// Starts, watches and cancels the one probe the survey may run at a time.
pub struct Prober {
    feed: Arc<TapShared>,
    running: Option<Running>,
    tools: HashMap<Tool, Option<PathBuf>>,
}

impl Prober {
    /// A prober feeding from the IQ blocks of `feed`'s device; `known` pins decoder locations
    /// (empty in production: they are looked up).
    #[must_use]
    pub fn new(feed: Arc<TapShared>, known: &[(Tool, PathBuf)]) -> Self {
        Self {
            feed,
            running: None,
            tools: known
                .iter()
                .map(|(tool, path)| (*tool, Some(path.clone())))
                .collect(),
        }
    }

    /// The decoder's location, looked up once per survey.
    pub fn tool_path(&mut self, tool: Tool) -> Option<PathBuf> {
        self.tools
            .entry(tool)
            .or_insert_with(|| locate(tool))
            .clone()
    }

    /// Whether a probe is running (or still being reaped).
    #[must_use]
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The probe in flight.
    #[must_use]
    pub fn info(&self) -> Option<Info> {
        self.running.as_ref().map(|r| Info {
            freq_hz: r.freq_hz,
            tool: r.tool,
            elapsed_s: r.since.elapsed().as_secs(),
        })
    }

    /// Start a probe of `freq_hz` on the hop centred at `center_hz`. Returns `false` when one is
    /// already running or the decoder is not installed.
    pub fn start(&mut self, center_hz: u64, freq_hz: u64, spec: Spec) -> bool {
        if self.running.is_some() {
            return false;
        }
        let Some(program) = self.tool_path(spec.tool) else {
            return false;
        };
        let (tx, rx) = mpsc::sync_channel(QUEUE_CHUNKS);
        let cancel = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let plan = Plan {
            freq_hz,
            spec,
            program,
        };
        let thread = {
            let (cancel, failed) = (Arc::clone(&cancel), Arc::clone(&failed));
            std::thread::Builder::new()
                .name("sdrd-probe".into())
                .spawn(move || run_probe(&plan, &rx, &cancel, &failed))
        };
        let Ok(handle) = thread else {
            return false;
        };
        self.feed.probe.start(Job {
            center_hz,
            freq_hz,
            spec,
            tx,
            cancel: Arc::clone(&cancel),
            failed,
        });
        self.running = Some(Running {
            handle,
            cancel,
            freq_hz,
            tool: spec.tool,
            since: Instant::now(),
        });
        true
    }

    /// The finished probe's outcome, if one finished (reaps the thread).
    pub fn poll(&mut self) -> Option<Outcome> {
        if !self.running.as_ref()?.handle.is_finished() {
            return None;
        }
        let running = self.running.take()?;
        self.feed.probe.stop();
        running.handle.join().ok().flatten()
    }

    /// End the probe in flight without waiting: the feed stops at once (the device is free), the
    /// thread kills the decoder in the background and [`Self::poll`] reaps it.
    pub fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Release);
        }
        self.feed.probe.stop();
    }
}

struct Plan {
    freq_hz: u64,
    spec: Spec,
    program: PathBuf,
}

/// A decoder process with the threads that feed and read it. Dropping it (also when the probe
/// thread panics) kills the process and reaps everything, so no decoder outlives its probe.
struct Decoder {
    child: Child,
    input: Option<SyncSender<Arc<Vec<u8>>>>,
    writer: Option<JoinHandle<()>>,
    readers: Vec<JoinHandle<()>>,
}

impl Decoder {
    /// Hand a chunk to the decoder's writer without blocking. `false` once the decoder no longer
    /// takes input (its writer ended: the process exited or closed stdin).
    fn feed(&self, chunk: &Arc<Vec<u8>>) -> bool {
        match &self.input {
            Some(tx) => !matches!(
                tx.try_send(Arc::clone(chunk)),
                Err(TrySendError::Disconnected(_))
            ),
            None => false,
        }
    }

    /// Kill the process and join the threads (idempotent).
    fn finish(&mut self) {
        // Kill first: a writer blocked on a full pipe is released when the process is gone. The
        // whole group, so that a wrapper's child cannot keep the pipes (and the readers) open.
        // Only while the child is not reaped is its id certainly still ours.
        if self.writer.is_some()
            && let Ok(pid) = i32::try_from(self.child.id())
        {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
        let _ = self.child.kill();
        self.input = None;
        let _ = self.child.wait();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Writes the chunks to the decoder's stdin. Blocking here is harmless: the probe thread kills the
/// process at the deadline, which ends the write.
fn write_input(mut stdin: ChildStdin, rx: Receiver<Arc<Vec<u8>>>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while let Ok(chunk) = rx.recv() {
            if stdin.write_all(&chunk).is_err() {
                break;
            }
        }
    })
}

fn spawn_decoder(
    plan: &Plan,
    args: &[String],
    dir: &Path,
    tally: &Arc<Mutex<Tally>>,
    env: &[(&str, String)],
) -> Option<Decoder> {
    // nice (always on Debian) keeps the probe behind the DSP threads; stdbuf makes the decoder
    // print line by line. Both are optional.
    let mut words: Vec<std::ffi::OsString> = Vec::new();
    if let Some(nice) = find_on_path("nice") {
        words.extend([nice.into(), "-n".into(), NICE.into()]);
    }
    if plan.spec.tool != Tool::TetraRx
        && let Some(stdbuf) = find_on_path("stdbuf")
    {
        words.extend([stdbuf.into(), "-oL".into()]);
    }
    words.push(plan.program.clone().into());
    words.extend(args.iter().map(Into::into));
    let mut command = Command::new(&words[0]);
    command
        .args(&words[1..])
        .current_dir(dir)
        .process_group(0)
        .stdin(Stdio::piped());
    if plan.spec.tool == Tool::TetraRx {
        // tetra-rx reports through UDP; its console output is not read, so it must not fill a
        // pipe and block the decoder.
        command.stdout(Stdio::null()).stderr(Stdio::null());
    } else {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::debug!(%err, tool = plan.spec.tool.program(), "probe decoder did not start");
            return None;
        }
    };
    let (input, writer) = match child.stdin.take() {
        Some(stdin) => {
            let (tx, rx) = mpsc::sync_channel(WRITER_QUEUE);
            (Some(tx), Some(write_input(stdin, rx)))
        }
        None => (None, None),
    };
    let mut readers = Vec::new();
    let tool = plan.spec.tool;
    if tool != Tool::TetraRx {
        // stdout and stderr: dsd-fme logs on stderr, the others on stdout.
        if let Some(out) = child.stdout.take() {
            readers.push(read_lines(out, tool, Arc::clone(tally)));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(read_lines(err, tool, Arc::clone(tally)));
        }
    }
    Some(Decoder {
        child,
        input,
        writer,
        readers,
    })
}

/// Classify every line and drop it: only the sighting (protocol identity) is counted.
fn read_lines(
    stream: impl std::io::Read + Send + 'static,
    tool: Tool,
    tally: Arc<Mutex<Tally>>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut raw) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            // Only the start of a line is ever looked at; skip the rest of an overlong one.
            if raw.last() != Some(&b'\n') && reader.skip_until(b'\n').is_err() {
                break;
            }
            let line = String::from_utf8_lossy(&raw);
            if let Some(sighting) = parse_line(tool, &line)
                && let Ok(mut t) = tally.lock()
            {
                t.add(sighting);
            }
        }
    })
}

/// TETRA: the decoder reports through UDP datagrams; only the cell identity is kept.
fn listen_tetra(
    socket: std::net::UdpSocket,
    tally: Arc<Mutex<Tally>>,
    done: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
        let mut buf = [0u8; 2048];
        while !done.load(Ordering::Acquire) {
            let Ok((n, _)) = socket.recv_from(&mut buf) else {
                continue;
            };
            // The parser sees the whole datagram (including any short message text) and the
            // match below throws everything but the cell identity away.
            if let Some(Message::NetInfo {
                colour_code,
                mcc,
                mnc,
                ..
            }) = parse_datagram(&buf[..n])
                && let Ok(mut t) = tally.lock()
            {
                t.add(tetra_ident(colour_code, mcc, mnc));
            }
        }
    })
}

/// Prefix of the probes' scratch directories in the temp directory, followed by `<pid>-<n>`.
const SCRATCH_PREFIX: &str = "superhet-probe-";

/// Remove scratch directories a daemon left behind (killed mid-probe): those older than
/// `min_age`; a probe lives for seconds.
pub(super) fn remove_stale_scratch(root: &Path, min_age: Duration) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .and_then(|n| n.strip_prefix(SCRATCH_PREFIX))
            .is_some_and(|rest| {
                rest.split('-')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            });
        let old = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_dir)
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= min_age);
        if ours && old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn scratch_dir() -> Option<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("{SCRATCH_PREFIX}{}-{nanos}", std::process::id()));
    // Private to this process; `create` (not `create_all`) refuses a directory that already
    // exists, so nobody can have prepared it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(&dir).ok()?;
    Some(dir)
}

/// Run one probe to its end: time box, early success, cancellation or loss of the feed. `None`
/// when no evidence exists either way (not started, cancelled before it saw enough).
fn run_probe(
    plan: &Plan,
    rx: &Receiver<Vec<u8>>,
    cancel: &AtomicBool,
    failed: &AtomicBool,
) -> Option<Outcome> {
    let dir = scratch_dir()?;
    let result = probe_in(plan, rx, cancel, failed, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn probe_in(
    plan: &Plan,
    rx: &Receiver<Vec<u8>>,
    cancel: &AtomicBool,
    failed: &AtomicBool,
    dir: &Path,
) -> Option<Outcome> {
    let tool = plan.spec.tool;
    let tally = Arc::new(Mutex::new(Tally::default()));
    let done = Arc::new(AtomicBool::new(false));
    let mut env: Vec<(&str, String)> = Vec::new();
    let mut listener = None;
    if tool == Tool::Direwolf {
        std::fs::write(dir.join("direwolf.conf"), DIREWOLF_CONF).ok()?;
    }
    if tool == Tool::TetraRx {
        let socket = std::net::UdpSocket::bind(("127.0.0.1", 0)).ok()?;
        let port = socket.local_addr().ok()?.port();
        env.push(("TETRA_HACK_PORT", port.to_string()));
        env.push(("TETRA_HACK_IP", "127.0.0.1".into()));
        env.push(("TETRA_HACK_RXID", "0".into()));
        listener = Some(listen_tetra(socket, Arc::clone(&tally), Arc::clone(&done)));
    }
    let mut decoders: Vec<Decoder> = arg_sets(tool)
        .iter()
        .filter_map(|args| spawn_decoder(plan, args, dir, &tally, &env))
        .collect();
    let started = Instant::now();
    let mut data_since: Option<Instant> = None;
    let mut first_sighting: Option<Instant> = None;
    if !decoders.is_empty() {
        let timebox = Duration::from_secs(u64::from(plan.spec.timebox_s));
        let mut demod = (tool == Tool::TetraRx).then(|| Demod::new(false));
        let (mut carry, mut iq, mut bits): (Vec<u8>, Vec<Complex32>, Vec<u8>) =
            (Vec::new(), Vec::new(), Vec::new());
        loop {
            if cancel.load(Ordering::Acquire) || started.elapsed() >= timebox {
                break;
            }
            let chunk = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(chunk) => chunk,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(since) = first_sighting
                        && since.elapsed() >= GRACE_AFTER_SYNC
                    {
                        break;
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            data_since.get_or_insert_with(Instant::now);
            let payload = match demod.as_mut() {
                Some(demod) => {
                    iq.clear();
                    bits.clear();
                    parse_cf32(&mut carry, &chunk, &mut iq);
                    demod.process(&iq, &mut bits);
                    Arc::new(bits.clone())
                }
                None => Arc::new(chunk),
            };
            // A decoder whose input is gone is out; when none is left the probe ends.
            if decoders.iter().filter(|d| d.feed(&payload)).count() == 0 {
                break;
            }
            let frames = tally.lock().map_or(0, |t| t.frames());
            if frames > 0 {
                let since = *first_sighting.get_or_insert_with(Instant::now);
                if frames >= ENOUGH_FRAMES || since.elapsed() >= GRACE_AFTER_SYNC {
                    break;
                }
            }
        }
    }
    done.store(true, Ordering::Release);
    for decoder in &mut decoders {
        decoder.finish();
    }
    drop(decoders);
    if let Some(listener) = listener {
        let _ = listener.join();
    }
    let seconds = data_since.map_or(0.0, |t| t.elapsed().as_secs_f32());
    let tally = tally.lock().map(|t| t.clone()).unwrap_or_default();
    let cancelled = cancel.load(Ordering::Acquire) || failed.load(Ordering::Acquire);
    let watched = f32::from(u16::try_from(plan.spec.timebox_s).unwrap_or(30)) * 0.6;
    if tally.frames() > 0 {
        Some(Outcome::from_tally(
            plan.freq_hz,
            &plan.spec,
            &tally,
            seconds,
        ))
    } else if !cancelled && seconds >= watched {
        // A full look without a sync: worth recording, silence is no proof though.
        Some(Outcome::from_tally(
            plan.freq_hz,
            &plan.spec,
            &tally,
            seconds,
        ))
    } else {
        None
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
