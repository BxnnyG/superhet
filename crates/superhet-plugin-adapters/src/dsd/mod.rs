//! The DMR / dPMR / NXDN plugin (`plugins/dsd`, `docs/plugins-dsd.md`): a framed-transport adapter
//! around `dsd-fme`, which the **user installs**. The decoder (and with it the AMBE+2 / AMBE vocoder
//! `dsd-fme` links) is not part of this repository, the image or any release, and the adapter never
//! downloads anything (ADR-0018, ADR-0005).
//!
//! ```text
//!  host (48 kHz FM discriminator audio, s16le, `samples` frames) --> dsd-fme -i -  stdin
//!  host <-- audio (48 kHz mono) <-- resampler <-- 8 kHz decoded voice <-- dsd-fme -o -  stdout
//!  host <-- event / status       <-- call tracker <-- log lines (sync, link control, data,
//!                                   + survey          trunking signalling) <-- dsd-fme stderr
//! ```
//!
//! The tool writes one channel per DMR slot, and copies the only talking slot to both. `play`
//! takes it apart again, so that one slot can be heard and an encrypted one withheld.
//!
//! Without the tool the plugin stays up and reports `tool.state = "missing"` in its status
//! document (the web UI shows "needs dsd-fme" and where to read how to install it); with a tool
//! that decodes but cannot produce audio, the events still flow.

pub mod call;
pub mod choice;
pub mod lines;
pub mod survey;

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use superhet_dsp::resample::Resampler;
use superhet_plugin_protocol::framed::{CAPABILITY_TUNED, FrameKind, TUNED_COMMAND};

use crate::dab::link::{self, Link};
use crate::m17::{HEARTBEAT_EVERY, INPUT_QUEUE, TICK, feed, handle, spawn, unix_ms};
use call::{Emit, Tracker};
use choice::{Choice, Wish};
use lines::Protocol;

/// Name of the tool, looked up on `PATH` and in `bin/` of the plugin directory.
pub const TOOL: &str = "dsd-fme";
/// Environment variable with the full path of the tool (the plugin host passes it through).
pub const PATH_ENV: &str = "SUPERHET_DSD_FME_PATH";
/// Unrecognised lines forwarded to the host log (the tool prints a lot).
const MAX_LOGGED_LINES: usize = 20;
/// Last lines of the tool's output kept for the error report when it dies.
const KEEP_LINES: usize = 6;
/// A status document that says nothing about calls or what is heard follows the last one after
/// this long at the earliest.
const STATUS_GAP_MS: u64 = 500;
/// Times and counters alone are published this often.
const STALE_EVERY: Duration = Duration::from_secs(2);
/// The tool logs a burst before it writes its voice, but on another pipe: give that line's
/// thread the time to be first.
const AUDIO_LAG: Duration = Duration::from_millis(20);
/// Voice frames handled at once (20 ms).
const BLOCK: usize = 160;
/// A tuning change smaller than this is the same channel (fine tuning).
const SAME_CARRIER_HZ: u64 = 2_000;
/// After a retune the tool still works on samples of the old carrier; what it says this long is
/// ignored.
const RETUNE_HOLD_MS: u64 = 500;

/// Instance configuration (`plugins/dsd/schema/config.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `None` = let the tool detect the protocol.
    pub protocol: Option<Protocol>,
    /// Pass the decoded voice on. `false` runs the tool without audio output: events only.
    pub audio: bool,
    /// Do not play the audio of encrypted calls.
    pub mute_encrypted: bool,
    /// Overrides the tool's frame-type switch (`-fs`, `-fn`, ...), for builds that spell it
    /// differently.
    pub frame_flag: Option<String>,
    /// Which slot is heard at the start (the control message `voice` changes it while running).
    pub voice: Wish,
    /// Why the config member `voice` was not taken over (`auto` applies then).
    pub voice_refused: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            protocol: None,
            audio: true,
            mute_encrypted: true,
            frame_flag: None,
            voice: Wish::default(),
            voice_refused: None,
        }
    }
}

impl Config {
    /// # Errors
    /// An unknown key or a value of the wrong type.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let mut config = Self::default();
        let Some(object) = value.as_object() else {
            return if value.is_null() {
                Ok(config)
            } else {
                Err("config must be an object".to_owned())
            };
        };
        for (key, value) in object {
            if key == "voice" {
                // Not worth stopping the decoder for.
                match Wish::from_json(value) {
                    Ok(voice) => config.voice = voice,
                    Err(err) => config.voice_refused = Some(err),
                }
                continue;
            }
            let flag = || {
                value
                    .as_bool()
                    .ok_or_else(|| format!("config.{key} must be true or false"))
            };
            match key.as_str() {
                "protocol" => {
                    config.protocol = match value.as_str() {
                        Some("auto") => None,
                        Some("dmr") => Some(Protocol::Dmr),
                        Some("dpmr") => Some(Protocol::Dpmr),
                        Some("nxdn") => Some(Protocol::Nxdn),
                        _ => return Err("config.protocol must be auto, dmr, dpmr or nxdn".into()),
                    }
                }
                "audio" => config.audio = flag()?,
                "mute_encrypted" => config.mute_encrypted = flag()?,
                "frame_flag" => {
                    let text = value.as_str().unwrap_or_default();
                    let ok = text.len() >= 3
                        && text.len() <= 4
                        && text.starts_with("-f")
                        && text[2..].chars().all(|c| c.is_ascii_alphanumeric());
                    if !ok {
                        return Err("config.frame_flag must look like -fs".into());
                    }
                    config.frame_flag = Some(text.to_owned());
                }
                other => return Err(format!("unknown config key {other:?}")),
            }
        }
        Ok(config)
    }

    /// Channels of the tool's voice output: DMR and auto write one channel per slot, the others
    /// are mono (`pulse_digi_out_channels` in `dsd_main.c`).
    pub fn output_channels(&self) -> usize {
        if let Some(flag) = &self.frame_flag {
            return if matches!(flag.as_str(), "-fa" | "-fs") {
                2
            } else {
                1
            };
        }
        match self.protocol {
            None | Some(Protocol::Dmr) => 2,
            Some(Protocol::Dpmr | Protocol::Nxdn) => 1,
        }
    }

    /// The tool's frame-type switch for the protocol (`dsd-fme -h`: `-fa` auto, `-fs` DMR, `-fm`
    /// dPMR, `-fn` NXDN 12.5 kHz).
    #[must_use]
    pub fn frame_switch(&self) -> String {
        if let Some(flag) = &self.frame_flag {
            return flag.clone();
        }
        match self.protocol {
            None => "-fa",
            Some(Protocol::Dmr) => "-fs",
            Some(Protocol::Dpmr) => "-fm",
            Some(Protocol::Nxdn) => "-fn",
        }
        .to_owned()
    }

    /// Arguments of `dsd-fme`: 48 kHz discriminator audio on stdin, decoded voice on stdout (or
    /// nowhere), the frame types of the protocol. No ncurses: the plain log on stderr is what the
    /// adapter reads.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        let output = if self.audio { "-" } else { "null" };
        ["-i", "-", "-o", output]
            .into_iter()
            .map(str::to_owned)
            // -Z: payload lines carry the manufacturer and the vocoder error counts.
            .chain([self.frame_switch(), "-Z".to_owned()])
            .collect()
    }
}

/// Where the tool is: `SUPERHET_DSD_FME_PATH` (a file, or a directory containing it), then `PATH`,
/// then `bin/dsd-fme` in the plugin directory (the host starts plugins there). `Err` lists what
/// was looked at.
///
/// # Errors
/// The places that were searched.
pub fn locate(
    env_path: Option<&str>,
    path_var: Option<&OsStr>,
    plugin_dir: &Path,
) -> Result<PathBuf, Vec<String>> {
    let mut searched = Vec::new();
    if let Some(given) = env_path.map(str::trim).filter(|p| !p.is_empty()) {
        let given = PathBuf::from(given);
        let file = if given.is_dir() {
            given.join(TOOL)
        } else {
            given
        };
        if file.is_file() {
            return Ok(file);
        }
        searched.push(format!("{PATH_ENV}={} (no such file)", file.display()));
    }
    let mut on_path = false;
    if let Some(path) = path_var {
        for dir in std::env::split_paths(path) {
            on_path = true;
            let candidate = dir.join(TOOL);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    searched.push(if on_path {
        format!("{TOOL} on PATH")
    } else {
        "PATH (empty)".to_owned()
    });
    let local = plugin_dir.join("bin").join(TOOL);
    if local.is_file() {
        return Ok(local);
    }
    searched.push(local.display().to_string());
    Err(searched)
}

/// The `tool` member of the status document.
fn tool_status(
    state: &str,
    path: Option<&Path>,
    searched: &[String],
    detail: Option<&str>,
) -> Value {
    let mut tool = json!({ "state": state, "name": TOOL });
    if let Some(path) = path {
        tool["path"] = json!(path.display().to_string());
    }
    if !searched.is_empty() {
        tool["searched"] = json!(searched);
    }
    if let Some(detail) = detail {
        tool["detail"] = json!(detail);
    }
    if state == "missing" {
        tool["message"] = json!(
            "dsd-fme is not installed. Superhet does not ship it (it carries the AMBE vocoder); \
             install it yourself, see docs/plugins-dsd.md."
        );
    }
    tool
}

struct Shared {
    link: Arc<Link>,
    tracker: Mutex<Tracker>,
    /// Which slot is heard. Always locked after the tracker.
    choice: Mutex<Choice>,
    /// Why nothing can be heard at all.
    unavailable: Option<&'static str>,
    /// Where the receiver is.
    tuned_hz: Mutex<Option<u64>>,
    /// Time (ms since `epoch`) of the last status document, and whether one is waiting.
    status_at: AtomicU64,
    status_due: AtomicBool,
    /// Time (ms since `epoch`, plus one) of the last retune; 0: none.
    retuned_at: AtomicU64,
    tool: Value,
    epoch: Instant,
    stopping: AtomicBool,
    tool_died: AtomicBool,
    /// Last lines of the tool's log, for the report when it dies.
    recent: Mutex<VecDeque<String>>,
}

impl Shared {
    fn now(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn tracker(&self) -> std::sync::MutexGuard<'_, Tracker> {
        self.tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn choice(&self) -> std::sync::MutexGuard<'_, Choice> {
        self.choice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Send events and, when anything changed, the new status. Called with the tracker lock held
    /// so the host sees the events in the order they happened.
    fn publish(&self, tracker: &mut Tracker, emits: &[Emit]) {
        let now = self.now();
        let selection_changed = {
            let mut choice = self.choice();
            for emit in emits {
                let Some(call) = emit.data["call"].as_str() else {
                    continue;
                };
                if emit.kind == "dsd.call.end" {
                    choice.ended(call, now);
                } else if emit.kind == "dsd.call.start" {
                    let lane = usize::from(emit.data["slot"] == 2);
                    choice.rename(&call::anonymous(lane), call);
                }
            }
            choice.take_changed(now)
        };
        let dirty = tracker.take_dirty() | selection_changed;
        if emits.is_empty() && !dirty {
            return;
        }
        for emit in emits {
            let _ = self.link.event(emit.kind, &emit.data);
        }
        let urgent = selection_changed || emits.iter().any(|e| e.kind.starts_with("dsd.call."));
        if urgent || self.status_gap_over() {
            self.publish_status(tracker);
        } else {
            self.status_due.store(true, Ordering::SeqCst);
        }
    }

    fn status_gap_over(&self) -> bool {
        self.now()
            .saturating_sub(self.status_at.load(Ordering::SeqCst))
            >= STATUS_GAP_MS
    }

    fn publish_status(&self, tracker: &Tracker) {
        self.status_at.store(self.now(), Ordering::SeqCst);
        self.status_due.store(false, Ordering::SeqCst);
        let mut status = tracker.status(&self.tool);
        self.choice().describe(
            &mut status,
            &tracker.candidates(),
            self.unavailable,
            self.now(),
        );
        let _ = self.link.status(&status);
    }

    /// The tool may still report what it heard before the last retune.
    fn settling(&self) -> bool {
        let at = self.retuned_at.load(Ordering::SeqCst);
        at != 0 && self.now().saturating_sub(at - 1) < RETUNE_HOLD_MS
    }

    /// The host says the receiver is on `hz`.
    fn retune(&self, hz: u64) {
        let mut tracker = self.tracker();
        let moved = {
            let mut tuned = self
                .tuned_hz
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let moved = tuned.is_some_and(|old| old.abs_diff(hz) >= SAME_CARRIER_HZ);
            if moved || tuned.is_none() {
                *tuned = Some(hz);
            }
            moved
        };
        if !moved {
            return;
        }
        let now = self.now();
        let emits = tracker.retune(now);
        self.retuned_at.store(now + 1, Ordering::SeqCst);
        self.publish(&mut tracker, &emits);
        self.choice().reset();
        self.publish_status(&tracker);
    }

    /// A control message of the host: `{"cmd": "voice", ...}` changes which slot is heard,
    /// `{"cmd": "tuned", ...}` says where the receiver is.
    fn control(&self, payload: &[u8]) {
        match parse_control(payload) {
            Ok(Control::Voice(wish)) => {
                let tracker = self.tracker();
                let mut choice = self.choice();
                choice.select(wish);
                choice.take_changed(self.now());
                drop(choice);
                self.publish_status(&tracker);
            }
            Ok(Control::Tuned(hz)) => self.retune(hz),
            Err(err) => {
                let _ = self.link.log(&format!("control message refused: {err}"));
            }
        }
    }

    fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the thread that reads the host socket.
        self.link.close();
    }
}

/// Close the plugin when the host closes stdin.
pub(crate) fn watch_stdin(on_close: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let mut sink = [0u8; 64];
        while std::io::stdin().read(&mut sink).is_ok_and(|n| n > 0) {}
        on_close();
    });
}

/// Run the plugin: connect to the host, serve until it goes away. `plugin_dir` is the directory
/// the host started the plugin in.
pub fn run(config: &Value, socket: &str, plugin_dir: &Path) -> ExitCode {
    let config = match Config::from_json(config) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };
    let (link, mut incoming, hello) = match link::connect_with(socket, &[CAPABILITY_TUNED]) {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("cannot reach the host at {socket}: {err}");
            return ExitCode::from(2);
        }
    };
    let link = Arc::new(link);
    if let Some(err) = &config.voice_refused {
        let _ = link.log(&format!("config.voice refused, using auto: {err}"));
    }
    let located = locate(
        std::env::var(PATH_ENV).ok().as_deref(),
        std::env::var_os("PATH").as_deref(),
        plugin_dir,
    );
    let program = match located {
        Ok(program) => program,
        Err(searched) => return idle_without_tool(&link, &mut incoming, &config, &searched),
    };
    let tool = tool_status("ready", Some(&program), &[], None);
    let mut child = match spawn(&program.display().to_string(), &config.args()) {
        Ok(child) => child,
        Err(err) => {
            let _ = link.log(&err);
            let _ = link.status(
                &json!({ "tool": tool_status("failed", Some(&program), &[], Some(&err)),
                "now": [], "last": null, "calls": 0 }),
            );
            eprintln!("{err}");
            return ExitCode::from(127);
        }
    };
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        return ExitCode::FAILURE;
    };
    let shared = Arc::new(Shared {
        link: Arc::clone(&link),
        tracker: Mutex::new(Tracker::new(config.mute_encrypted, config.protocol)),
        choice: Mutex::new(Choice::new(config.voice.clone())),
        unavailable: (!config.audio).then_some("disabled"),
        tuned_hz: Mutex::new(hello.freq_hz),
        status_at: AtomicU64::new(0),
        status_due: AtomicBool::new(false),
        retuned_at: AtomicU64::new(0),
        tool,
        epoch: Instant::now(),
        stopping: AtomicBool::new(false),
        tool_died: AtomicBool::new(false),
        recent: Mutex::new(VecDeque::new()),
    });
    {
        let mut tracker = shared.tracker();
        shared.publish_status(&tracker);
        tracker.take_dirty();
    }

    let (input, input_rx) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
    let writer = std::thread::spawn(move || feed(stdin, &input_rx));
    let audio = {
        let shared = Arc::clone(&shared);
        let channels = config.output_channels();
        std::thread::spawn(move || voice(stdout, channels, &shared))
    };
    let log = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || watch_stderr(stderr, &shared))
    };
    // Heartbeats and the end of calls whose transmitter vanished.
    {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut last_beat = Instant::now();
            let mut last_stale = Instant::now();
            while !shared.stopping.load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                if last_beat.elapsed() >= HEARTBEAT_EVERY {
                    if shared.link.heartbeat().is_err() {
                        return;
                    }
                    last_beat = Instant::now();
                }
                let mut tracker = shared.tracker();
                let emits = tracker.tick(shared.now());
                shared.publish(&mut tracker, &emits);
                if shared.status_due.load(Ordering::SeqCst) && shared.status_gap_over() {
                    shared.publish_status(&tracker);
                }
                if last_stale.elapsed() >= STALE_EVERY && tracker.take_stale() {
                    shared.publish_status(&tracker);
                    last_stale = Instant::now();
                }
            }
        });
    }
    {
        let shared = Arc::clone(&shared);
        watch_stdin(move || shared.stop());
    }

    loop {
        match incoming.read_frame() {
            Ok(Some(frame)) if frame.kind == FrameKind::Control => shared.control(&frame.payload),
            Ok(Some(frame)) => handle(&frame, &input),
            Ok(None) => break,
            Err(err) => {
                if !shared.stopping.load(Ordering::SeqCst) {
                    eprintln!("host connection: {err}");
                }
                break;
            }
        }
    }
    shared.stopping.store(true, Ordering::SeqCst);
    drop(input);
    // The tool ends when its input does; give it a moment, then make sure. The writer is joined
    // after that: it blocks for good while a tool that hangs does not read.
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                break child.wait().ok();
            }
        }
    };
    let _ = writer.join();
    let _ = audio.join();
    let _ = log.join();
    {
        let mut tracker = shared.tracker();
        let emits = tracker.shutdown(shared.now());
        shared.publish(&mut tracker, &emits);
    }
    if shared.tool_died.load(Ordering::SeqCst) {
        // The tool died on its own: end with an error so the host restarts the plugin, and say
        // what the tool said last.
        let recent: Vec<String> = shared
            .recent
            .lock()
            .map(|r| r.iter().cloned().collect())
            .unwrap_or_default();
        eprintln!(
            "{TOOL} ended with {status:?}; last output: {}",
            recent.join(" | ")
        );
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The tool is not installed: report it and wait to be stopped. The plugin does not exit, so the
/// host's supervisor does not restart it in a loop, and the status document tells the UI what to
/// show.
fn idle_without_tool(
    link: &Arc<Link>,
    incoming: &mut link::Incoming,
    config: &Config,
    searched: &[String],
) -> ExitCode {
    let _ = link.log(&format!(
        "{TOOL} is not installed (looked for: {}); see docs/plugins-dsd.md",
        searched.join(", ")
    ));
    let tracker = Tracker::new(config.mute_encrypted, config.protocol);
    let mut choice = Choice::new(config.voice.clone());
    let unavailable = Some("no-codec");
    let mut document = tracker.status(&tool_status("missing", None, searched, None));
    choice.describe(&mut document, &[], unavailable, 0);
    let _ = link.status(&document);
    let status = Arc::new(Mutex::new(document));
    let stopping = Arc::new(AtomicBool::new(false));
    {
        let link = Arc::clone(link);
        let stopping = Arc::clone(&stopping);
        let status = Arc::clone(&status);
        std::thread::spawn(move || {
            let mut last_beat = Instant::now();
            let mut last_status = Instant::now();
            while !stopping.load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                if last_beat.elapsed() >= HEARTBEAT_EVERY {
                    if link.heartbeat().is_err() {
                        return;
                    }
                    last_beat = Instant::now();
                }
                // A late joiner of the status document gets the state again now and then.
                if last_status.elapsed() >= Duration::from_secs(30) {
                    if let Ok(status) = status.lock() {
                        let _ = link.status(&status);
                    }
                    last_status = Instant::now();
                }
            }
        });
    }
    {
        let link = Arc::clone(link);
        watch_stdin(move || link.close());
    }
    // The samples the host sends have nowhere to go; the selection is still kept and shown.
    while let Ok(Some(frame)) = incoming.read_frame() {
        if frame.kind != FrameKind::Control {
            continue;
        }
        match parse_control(&frame.payload) {
            // Nothing is received, so nothing depends on the frequency.
            Ok(Control::Tuned(_)) => {}
            Ok(Control::Voice(wish)) => {
                choice.select(wish);
                if let Ok(mut status) = status.lock() {
                    choice.describe(&mut status, &[], unavailable, 0);
                    let _ = link.status(&status);
                }
            }
            Err(err) => {
                let _ = link.log(&format!("control message refused: {err}"));
            }
        }
    }
    stopping.store(true, Ordering::SeqCst);
    ExitCode::SUCCESS
}

enum Control {
    Voice(Wish),
    Tuned(u64),
}

/// `{"cmd": "voice", "mode": ..}` (see [`Wish::from_json`]) or `{"cmd": "tuned", "freq_hz": ..}`.
fn parse_control(payload: &[u8]) -> Result<Control, String> {
    let mut message: Value = serde_json::from_slice(payload).map_err(|err| err.to_string())?;
    let object = message.as_object_mut().ok_or("not an object")?;
    match object.remove("cmd").as_ref().and_then(Value::as_str) {
        Some("voice") => Wish::from_json(&message).map(Control::Voice),
        Some(TUNED_COMMAND) => message["freq_hz"]
            .as_u64()
            .map(Control::Tuned)
            .ok_or_else(|| "freq_hz must be a number".to_owned()),
        _ => Err("cmd must be \"voice\"".to_owned()),
    }
}

/// The two channels of a block, when they differ: one per slot then. When they are the same, the
/// tool carries one slot on both (or nothing).
fn split(block: &[f32], channels: usize) -> Option<[Vec<f32>; 2]> {
    let frames = block.as_chunks::<2>().0;
    if channels != 2 || frames.iter().all(|f| f[0] == f[1]) {
        return None;
    }
    Some([0, 1].map(|c| frames.iter().map(|f| f[c]).collect()))
}

/// What of a block of the tool's voice (`channels` interleaved) is to be heard, as mono; `None`
/// when nothing of it is.
fn play(block: &[f32], channels: usize, shared: &Shared) -> Option<Vec<f32>> {
    let slots = split(block, channels);
    let frames = block.len() / channels;
    let mut tracker = shared.tracker();
    let now = shared.now();
    let lanes = match slots {
        Some(_) => vec![0, 1],
        None => {
            let mut lanes = tracker.voiced(now);
            // One stream is one slot's voice. While two seem to talk, the second has only just
            // begun (or the first has ended unnoticed): it is the one talking longer.
            if block.iter().any(|v| *v != 0.0) {
                lanes.truncate(1);
            }
            lanes
        }
    };
    let mut choice = shared.choice();
    let mut mix = vec![0.0f32; frames];
    let mut heard = false;
    for lane in lanes {
        let candidate = tracker.candidate(lane, now);
        tracker.decoded(lane, frames as u64, now);
        // A silent channel is nobody talking (or withheld by the tool itself).
        let channel = slots.as_ref().map(|s| &s[lane]);
        if channel.is_some_and(|c| c.iter().all(|v| *v == 0.0)) {
            continue;
        }
        if !choice.offer(candidate, now) {
            continue;
        }
        match channel {
            Some(channel) => {
                for (out, v) in mix.iter_mut().zip(channel) {
                    *out = (*out + v).clamp(-1.0, 1.0);
                }
            }
            // One stream on both channels.
            None => {
                for (out, frame) in mix.iter_mut().zip(block.chunks_exact(channels)) {
                    *out = frame[0];
                }
            }
        }
        heard = true;
    }
    if choice.take_changed(now) {
        drop(choice);
        shared.publish_status(&tracker);
    }
    heard.then_some(mix)
}

/// Decoded voice (8 kHz s16le, `channels` interleaved) to 48 kHz s16le mono for the host.
fn voice(mut stdout: impl Read, channels: usize, shared: &Shared) {
    let mut resampler = Resampler::new(8000.0, 48_000.0);
    let mut buf = vec![0u8; 8192];
    let mut carry: Option<u8> = None;
    let mut pending: Vec<f32> = Vec::new();
    let mut output: Vec<f32> = Vec::new();
    loop {
        let n = match stdout.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut bytes = carry.take().into_iter().chain(buf[..n].iter().copied());
        while let (Some(low), high) = (bytes.next(), bytes.next()) {
            match high {
                Some(high) => pending.push(f32::from(i16::from_le_bytes([low, high])) / 32768.0),
                None => carry = Some(low),
            }
        }
        std::thread::sleep(AUDIO_LAG);
        // Whole frames only; a partial one waits for the next read.
        let whole = pending.len() - pending.len() % channels;
        output.clear();
        for block in pending[..whole].chunks(BLOCK * channels) {
            match play(block, channels, shared) {
                Some(mono) => resampler.process(&mono, &mut output),
                // Keep the filter state in step with the stream, send nothing.
                None => resampler.reset(),
            }
        }
        pending.drain(..whole);
        let pcm: Vec<u8> = output
            .iter()
            .flat_map(|v| {
                let sample = (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
                sample.to_le_bytes()
            })
            .collect();
        if !pcm.is_empty() && shared.link.audio(&pcm).is_err() {
            break;
        }
    }
    // The tool closed its output: it is gone (or was asked to end).
    if !shared.stopping.load(Ordering::SeqCst) {
        shared.tool_died.store(true, Ordering::SeqCst);
        shared.stop();
    }
}

/// A line that is not for the host's log: frame dumps (which carry what stations sent) and
/// anything with key material.
fn private(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    // Frame dumps, key material and message indicators, and what stations sent about
    // themselves: texts, aliases, positions, dialled digits.
    let quoted = [
        "payload",
        "key",
        "mi(",
        "mi:",
        "mi mismatch",
        "text",
        "message",
        "alias",
        "lat:",
        "gps",
        "nmea",
        "locn",
        "udt",
        "dialer",
        "??:",
    ];
    lower.starts_with("ambe ")
        || lower.starts_with("sb:")
        || quoted.iter().any(|mark| lower.contains(mark))
        || lower
            .chars()
            .all(|c| c.is_ascii_hexdigit() || " []".contains(c))
}

/// The tool's log: link control starts calls, terminators and silence end them.
fn watch_stderr(stderr: impl Read, shared: &Shared) {
    let mut reader = BufReader::new(stderr);
    let mut raw = Vec::new();
    let mut logged = 0usize;
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&raw);
        // Progress output uses carriage returns inside a line.
        for part in text.split(['\r', '\n']) {
            let part = lines::clean(part);
            if part.is_empty() {
                continue;
            }
            if !private(&part)
                && let Ok(mut recent) = shared.recent.lock()
            {
                if recent.len() == KEEP_LINES {
                    recent.pop_front();
                }
                recent.push_back(part.clone());
            }
            match lines::parse_line(&part) {
                Some(_) if shared.settling() => {}
                Some(line) => {
                    let mut tracker = shared.tracker();
                    let emits = tracker.line(line, shared.now(), unix_ms());
                    shared.publish(&mut tracker, &emits);
                }
                None => {
                    // Mention what the parser skipped, a few lines only: it helps to tell a
                    // tool whose log looks different from one that is merely quiet.
                    if logged < MAX_LOGGED_LINES && !part.starts_with("Sync:") && !private(&part) {
                        logged += 1;
                        let _ = shared.link.log(&part);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_detect_the_protocol_and_play_clear_audio() {
        let config = Config::from_json(&Value::Null).expect("null is fine");
        assert_eq!(config, Config::default());
        assert_eq!(config.args(), ["-i", "-", "-o", "-", "-fa", "-Z"]);
        assert_eq!(config.output_channels(), 2);
        assert!(config.mute_encrypted);
    }

    #[test]
    fn the_protocol_picks_the_frame_switch() {
        for (name, flag) in [
            ("dmr", "-fs"),
            ("dpmr", "-fm"),
            ("nxdn", "-fn"),
            ("auto", "-fa"),
        ] {
            let config = Config::from_json(&json!({ "protocol": name })).expect("valid");
            assert_eq!(config.frame_switch(), flag, "{name}");
        }
        let config =
            Config::from_json(&json!({"protocol": "dmr", "frame_flag": "-fr"})).expect("valid");
        assert_eq!(config.args().get(4).map(String::as_str), Some("-fr"));
    }

    #[test]
    fn without_audio_the_tool_gets_no_output_device() {
        let config = Config::from_json(&json!({"audio": false})).expect("valid");
        assert_eq!(config.args(), ["-i", "-", "-o", "null", "-fa", "-Z"]);
    }

    #[test]
    fn bad_config_is_refused() {
        for bad in [
            json!({"protocol": "tetra"}),
            json!({"audio": "yes"}),
            json!({"frame_flag": "-o /etc/passwd"}),
            json!({"frame_flag": "--help"}),
            json!({"gain": 2}),
            json!([1]),
        ] {
            assert!(Config::from_json(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_tool_is_found_by_variable_path_or_plugin_dir_in_that_order() {
        let root = std::env::temp_dir().join(format!("superhet-dsd-locate-{}", std::process::id()));
        let (on_path, plugin) = (root.join("path"), root.join("plugin"));
        std::fs::create_dir_all(&on_path).expect("dir");
        std::fs::create_dir_all(plugin.join("bin")).expect("dir");
        let path_var = std::env::join_paths([&on_path]).expect("path");
        let none = |env: Option<&str>| locate(env, Some(&path_var), &plugin);
        assert_eq!(none(None).expect_err("nothing yet").len(), 2);

        std::fs::write(plugin.join("bin").join(TOOL), b"").expect("file");
        assert_eq!(none(None), Ok(plugin.join("bin").join(TOOL)));
        std::fs::write(on_path.join(TOOL), b"").expect("file");
        assert_eq!(none(None), Ok(on_path.join(TOOL)));
        let explicit = root.join("custom-dsd");
        std::fs::write(&explicit, b"").expect("file");
        assert_eq!(none(explicit.to_str()), Ok(explicit.clone()));
        // A directory works too; a bad variable is reported but does not hide the rest.
        assert_eq!(none(on_path.to_str()), Ok(on_path.join(TOOL)));
        assert_eq!(none(Some("/nonexistent/dsd-fme")), Ok(on_path.join(TOOL)));
        let _ = std::fs::remove_dir_all(&root);

        let err = locate(Some("/nonexistent/dsd-fme"), None, &root).expect_err("missing");
        assert!(err[0].contains("/nonexistent/dsd-fme"), "{err:?}");
        assert_eq!(err.len(), 3);
    }

    #[test]
    fn keys_indicators_texts_and_positions_stay_out_of_the_log() {
        for line in [
            " Slot 1 DMR PI H- ALG ID: 21; KEY ID: 07;",
            " MI(32): 12345678;",
            " LE MI: 123456789",
            " Slot 1 PI/LFSR and Late Entry MI Mismatch - 0001 : 0002 ",
            " Text: _see you at the north gate",
            " Slot 1 - SRC: 1; TGT: 2; UDT ISO8 Text: hello",
            " Slot 0 - Talker Alias Block Num: 1; Valid Block; Talker Alias: N0CALL",
            " Lat: 52.51630 Lon: 13.37770 (52.51630, 13.37770)",
            " Embedded GPS: Lat: 48.1",
        ] {
            assert!(private(line), "{line}");
        }
        assert!(!private("Audio Out Device: -"));
    }

    #[test]
    fn two_equal_channels_are_one_slot_and_different_ones_are_two() {
        assert_eq!(split(&[0.5, 0.5, 0.25, 0.25], 2), None);
        assert_eq!(
            split(&[0.5, 0.0, 0.25, 0.125], 2),
            Some([vec![0.5, 0.25], vec![0.0, 0.125]])
        );
        assert_eq!(split(&[0.5, 0.25], 1), None);
    }
}
