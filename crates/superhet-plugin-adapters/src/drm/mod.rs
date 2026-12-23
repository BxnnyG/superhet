//! The DRM plugin (`plugins/drm`, `docs/plugins-drm.md`): a framed-transport adapter around
//! Dream's console receiver (`dream`, GPL-2.0-or-later, a separate process; ADR-0038).
//!
//! ```text
//!  host (VFO baseband, cs16 at 48 kHz, `samples` frames) --> dream -c 6 -I -   stdin
//!  host <-- audio (48 kHz mono)     <-- dream -O -mono                          stdout
//!  host <-- event / status          <-- status poller <-- dream --status-file   JSON, once a second
//!                                                     <-- dream stderr          codec libraries
//! ```
//!
//! Dream is the only maintained DRM receiver that runs headless (`--status-file`, raw samples on
//! stdin and stdout exist since 2.4). The adapter runs it in a private temporary directory
//! (Dream writes `Dream.ini` and its data files into the working directory), feeds it the VFO's
//! complex baseband and turns what it reports into events and a status document
//! ([`status`]). Without the tool, or with a Dream too old to have `--status-file`, the plugin
//! stays up and says so in the status document (`tool.state`), like the DMR plugin does.

pub mod status;

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::dab::link::{self, Link};
use crate::dsd::watch_stdin;
use crate::m17::{HEARTBEAT_EVERY, INPUT_QUEUE, TICK, feed, handle, on_path};
use status::{Emit, Snapshot, Tracker};

/// Name of the tool, looked up on `PATH` and in `bin/` of the plugin directory.
pub const TOOL: &str = "dream";
/// Environment variable with the full path of the tool (the plugin host passes it through): a
/// file, or a directory containing `dream`.
pub const PATH_ENV: &str = "SUPERHET_DREAM_PATH";
/// The status file is read this often (Dream rewrites it once a second).
const POLL: Duration = Duration::from_millis(500);
/// Dream writes the status file about once a second while it gets input.
const STALE_AFTER: Duration = Duration::from_secs(5);
const MAX_STATUS_BYTES: u64 = 64 * 1024;
const MAX_LINE_BYTES: u64 = 4096;
const MAX_LINE_CHARS: usize = 512;
/// Unrecognised lines of the tool's log forwarded to the host log.
const MAX_LOGGED_LINES: usize = 20;
/// Last lines of the tool's output kept for the error report when it dies.
const KEEP_LINES: usize = 6;
/// Sample rate of the plugin's input and of the decoded audio (manifest `[input]` / `[output.audio]`).
const RATE: &str = "48000";
/// The status file option Dream got in 2.4; without it there is nothing to read.
const STATUS_OPTION: &str = "--status-file";

/// Instance configuration (`plugins/drm/schema/config.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Pass the decoded audio on. `false` still decodes and reports, but plays nothing.
    pub audio: bool,
    /// The spectrum is mirrored (a receiver chain that inverts it): Dream's "I/Q negative".
    pub invert: bool,
    /// Iterations of the multilevel decoder, 0 to 4 (Dream's default is 1; more costs CPU and
    /// helps a little in poor conditions).
    pub mlc_iterations: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            audio: true,
            invert: false,
            mlc_iterations: 1,
        }
    }
}

impl Config {
    /// # Errors
    /// An unknown key or a value of the wrong type or range.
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
            let flag = || {
                value
                    .as_bool()
                    .ok_or_else(|| format!("config.{key} must be true or false"))
            };
            match key.as_str() {
                "audio" => config.audio = flag()?,
                "invert" => config.invert = flag()?,
                "mlc_iterations" => {
                    config.mlc_iterations = value
                        .as_u64()
                        .filter(|n| *n <= 4)
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("config.mlc_iterations must be 0 to 4")?;
                }
                other => return Err(format!("unknown config key {other:?}")),
            }
        }
        Ok(config)
    }

    /// Arguments of `dream`: console receiver, the VFO's baseband (complex, 0 Hz IF) on stdin,
    /// mono audio on stdout, the status file in `status_file`.
    #[must_use]
    pub fn args(&self, status_file: &Path) -> Vec<String> {
        let mut args: Vec<String> = [
            "-n",
            "-c",
            if self.invert { "7" } else { "6" },
            "-I",
            "-",
            "-O",
            "-mono",
            "--sigsrate",
            RATE,
            "--audsrate",
            RATE,
            "-i",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        args.push(self.mlc_iterations.to_string());
        args.push(STATUS_OPTION.to_owned());
        args.push(status_file.display().to_string());
        if !self.audio {
            args.extend(["-m", "1"].map(str::to_owned));
        }
        args
    }
}

/// Where the tool is: `SUPERHET_DREAM_PATH` (a file, or a directory containing it), then `PATH`,
/// then `bin/dream` in the plugin directory. `Err` lists what was looked at.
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
            return Ok(absolute(file));
        }
        searched.push(format!("{PATH_ENV}={} (no such file)", file.display()));
    }
    let mut on_path = false;
    if let Some(path) = path_var {
        for dir in std::env::split_paths(path) {
            on_path = true;
            let candidate = dir.join(TOOL);
            if candidate.is_file() {
                return Ok(absolute(candidate));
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
        return Ok(absolute(local));
    }
    searched.push(local.display().to_string());
    Err(searched)
}

/// The tool is started in a private working directory, where a relative path would no longer
/// lead to it.
fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// Does this Dream have the headless interface (`--status-file`)? Dream prints its usage on
/// `--help`; versions before 2.4 do not list the option.
///
/// # Errors
/// The tool could not be run, or it is too old.
pub fn check_tool(program: &Path) -> Result<(), String> {
    let mut child = Command::new(program)
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot run {}: {err}", program.display()))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} did not answer --help", program.display()));
            }
        }
    }
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut text);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut text);
    }
    if text.contains(STATUS_OPTION) {
        Ok(())
    } else {
        Err(format!(
            "{} has no {STATUS_OPTION} (Dream 2.4 or newer is needed)",
            program.display()
        ))
    }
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
    match state {
        "missing" => {
            tool["message"] = json!(
                "Dream is not installed. The Superhet image ships it; a build without it needs \
                 Dream 2.4 or newer, see docs/plugins-drm.md."
            );
        }
        "unsupported" => {
            tool["message"] = json!(
                "This Dream is too old: it has no headless status interface (needs Dream 2.4 or \
                 newer), see docs/plugins-drm.md."
            );
        }
        _ => {}
    }
    tool
}

/// What the tool said about its audio codecs on stderr.
#[derive(Default)]
struct Codecs {
    /// `Some(true)`: FAAD2 DRM library loaded; `Some(false)`: reported missing; `None`: not said.
    aac: Option<bool>,
    xhe_aac: bool,
}

impl Codecs {
    /// Update from one stderr line; true when the line was about codecs.
    fn line(&mut self, line: &str) -> bool {
        if line.contains("Got FAAD2 library") {
            self.aac = Some(true);
        } else if line.contains("No usable FAAD2") || line.contains("FAAD2 library without DRM") {
            self.aac = Some(false);
        } else if line.contains("Adding FDK codec") {
            self.xhe_aac = true;
        } else {
            return false;
        }
        true
    }

    fn json(&self) -> Value {
        json!({
            "aac": match self.aac { Some(true) => "ready", Some(false) => "missing", None => "unknown" },
            "xhe_aac": self.xhe_aac,
        })
    }
}

struct Shared {
    link: Arc<Link>,
    tracker: Mutex<Tracker>,
    tool: Mutex<Value>,
    stopping: AtomicBool,
    tool_died: AtomicBool,
    audio: bool,
    /// Last lines of the tool's log, for the report when it dies.
    recent: Mutex<VecDeque<String>>,
}

impl Shared {
    fn tracker(&self) -> std::sync::MutexGuard<'_, Tracker> {
        self.tracker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn tool(&self) -> Value {
        self.tool
            .lock()
            .map(|t| t.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    /// Send events and, when anything changed, the new status. Called with the tracker lock held
    /// so the host sees the events in the order they happened.
    fn publish(&self, tracker: &mut Tracker, emits: &[Emit]) {
        let dirty = tracker.take_dirty();
        if emits.is_empty() && !dirty {
            return;
        }
        for emit in emits {
            let _ = self.link.event(emit.kind, &emit.data);
        }
        let _ = self.link.status(&tracker.status(&self.tool()));
    }

    fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the thread that reads the host socket.
        self.link.close();
    }
}

/// Start the tool in `workdir` (Dream keeps its settings and data files in the working
/// directory). `stdbuf -o0` makes every audio block leave at once: Dream writes through C stdio,
/// which buffers 4 KiB on a pipe (43 ms of mono audio at 48 kHz).
fn spawn(program: &Path, args: &[String], workdir: &Path) -> Result<Child, String> {
    let attempt = |mut command: Command| {
        command
            .current_dir(workdir)
            .env("HOME", workdir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    };
    if let Some(stdbuf) = on_path("stdbuf") {
        let mut command = Command::new(stdbuf);
        command.arg("-o0").arg(program).args(args);
        if let Ok(child) = attempt(command) {
            return Ok(child);
        }
    }
    let mut command = Command::new(program);
    command.args(args);
    attempt(command).map_err(|err| format!("cannot start {}: {err}", program.display()))
}

/// A private working directory for the tool; removed again on drop.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create() -> std::io::Result<Self> {
        let base = std::env::temp_dir();
        let name = format!(
            "superhet-drm-{}-{}",
            std::env::var("SUPERHET_INSTANCE_ID").unwrap_or_else(|_| "x".to_owned()),
            std::process::id()
        );
        // The instance id comes from the host; keep to file name characters anyway.
        let name: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = base.join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    let (link, mut incoming, _hello) = match link::connect(socket) {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("cannot reach the host at {socket}: {err}");
            return ExitCode::from(2);
        }
    };
    let link = Arc::new(link);
    let located = locate(
        std::env::var(PATH_ENV).ok().as_deref(),
        std::env::var_os("PATH").as_deref(),
        plugin_dir,
    );
    let program = match located {
        Ok(program) => program,
        Err(searched) => {
            return idle(
                &link,
                &mut incoming,
                &tool_status("missing", None, &searched, None),
                "dream is not installed",
            );
        }
    };
    if let Err(detail) = check_tool(&program) {
        return idle(
            &link,
            &mut incoming,
            &tool_status("unsupported", Some(&program), &[], Some(&detail)),
            &detail,
        );
    }
    let workdir = match WorkDir::create() {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("cannot create a working directory: {err}");
            return ExitCode::FAILURE;
        }
    };
    let status_file = workdir.path().join("status.json");
    let mut child = match spawn(&program, &config.args(&status_file), workdir.path()) {
        Ok(child) => child,
        Err(err) => {
            let _ = link.log(&err);
            let _ = link.status(&Tracker::new().status(&tool_status(
                "failed",
                Some(&program),
                &[],
                Some(&err),
            )));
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
    let mut tool = tool_status("ready", Some(&program), &[], None);
    tool["codecs"] = Codecs::default().json();
    let shared = Arc::new(Shared {
        link: Arc::clone(&link),
        tracker: Mutex::new(Tracker::new()),
        tool: Mutex::new(tool),
        stopping: AtomicBool::new(false),
        tool_died: AtomicBool::new(false),
        audio: config.audio,
        recent: Mutex::new(VecDeque::new()),
    });
    {
        let mut tracker = shared.tracker();
        let _ = link.status(&tracker.status(&shared.tool()));
        tracker.take_dirty();
    }

    let (input, input_rx) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
    let writer = std::thread::spawn(move || feed(stdin, &input_rx));
    let audio = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || voice(stdout, &shared))
    };
    let log = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || watch_stderr(stderr, &shared))
    };
    // Heartbeats and the status file.
    {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || poll_status(&status_file, &shared));
    }
    {
        let shared = Arc::clone(&shared);
        watch_stdin(move || shared.stop());
    }

    loop {
        match incoming.read_frame() {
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
    // Kill before joining the writer: a tool that stopped reading leaves it blocked on a full
    // pipe. (Dream also ends only a while after its input does; do not wait for that.)
    let _ = child.kill();
    let status = child.wait().ok();
    drop(input);
    let _ = writer.join();
    let _ = audio.join();
    let _ = log.join();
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

/// The tool is not installed or not usable: report it and wait to be stopped. The plugin does
/// not exit, so the host's supervisor does not restart it in a loop, and the status document
/// tells the UI what to show.
fn idle(link: &Arc<Link>, incoming: &mut link::Incoming, tool: &Value, log_line: &str) -> ExitCode {
    let _ = link.log(&format!("{log_line}; see docs/plugins-drm.md"));
    let status = Tracker::new().status(tool);
    let _ = link.status(&status);
    let stopping = Arc::new(AtomicBool::new(false));
    {
        let link = Arc::clone(link);
        let stopping = Arc::clone(&stopping);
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
                    let _ = link.status(&status);
                    last_status = Instant::now();
                }
            }
        });
    }
    {
        let link = Arc::clone(link);
        watch_stdin(move || link.close());
    }
    // The samples the host sends have nowhere to go.
    while let Ok(Some(_)) = incoming.read_frame() {}
    stopping.store(true, Ordering::SeqCst);
    ExitCode::SUCCESS
}

/// Heartbeats, and the status file turned into events and status documents.
fn poll_status(path: &Path, shared: &Shared) {
    let mut last_beat = Instant::now();
    let mut last_bad = Vec::new();
    let mut written = Freshness::default();
    while !shared.stopping.load(Ordering::SeqCst) {
        std::thread::sleep(POLL);
        if last_beat.elapsed() >= HEARTBEAT_EVERY {
            if shared.link.heartbeat().is_err() {
                return;
            }
            last_beat = Instant::now();
        }
        let Some((mut bytes, modified)) = read_status(path) else {
            continue;
        };
        // Dream rewrites the file only while it gets input. A file left standing says nothing
        // about now: read it as "no signal", so the tracker reports the loss.
        if written.stale(modified, Instant::now()) {
            bytes = b"{}".to_vec();
        }
        // Every poll counts, also when the readings did not change: the tracker's debounce is in
        // polls (Dream's readings change every second, but a still picture is still a reading).
        match Snapshot::from_bytes(&bytes) {
            Ok(snapshot) => {
                let mut tracker = shared.tracker();
                let emits = tracker.update(snapshot);
                shared.publish(&mut tracker, &emits);
            }
            Err(err) => {
                // A half-read file cannot happen (renamed into place); a changed format can.
                if bytes != last_bad {
                    let _ = shared.link.log(&format!("{TOOL} status file: {err}"));
                    last_bad = bytes;
                }
            }
        }
    }
}

/// The status file (at most [`MAX_STATUS_BYTES`]) and when it was written.
fn read_status(path: &Path) -> Option<(Vec<u8>, SystemTime)> {
    let file = File::open(path).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_STATUS_BYTES).read_to_end(&mut bytes).ok()?;
    Some((bytes, modified))
}

/// How long ago the status file was last rewritten.
#[derive(Default)]
struct Freshness(Option<(SystemTime, Instant)>);

impl Freshness {
    fn stale(&mut self, modified: SystemTime, now: Instant) -> bool {
        match self.0 {
            Some((seen, since)) if seen == modified => now.duration_since(since) >= STALE_AFTER,
            _ => {
                self.0 = Some((modified, now));
                false
            }
        }
    }
}

/// The next line of the tool's log, decoded lossily and cut to [`MAX_LINE_CHARS`]; `None` at the
/// end. An endless line is read in pieces.
fn next_line(reader: &mut impl BufRead) -> Option<String> {
    let mut raw = Vec::new();
    match reader.take(MAX_LINE_BYTES).read_until(b'\n', &mut raw) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(
            String::from_utf8_lossy(&raw)
                .trim()
                .chars()
                .take(MAX_LINE_CHARS)
                .collect(),
        ),
    }
}

/// Decoded audio (48 kHz s16le mono) to the host.
fn voice(mut stdout: impl Read, shared: &Shared) {
    let mut buf = vec![0u8; 8192];
    let mut carry: Option<u8> = None;
    loop {
        let n = match stdout.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if !shared.audio {
            continue;
        }
        let mut pcm: Vec<u8> = carry
            .take()
            .into_iter()
            .chain(buf[..n].iter().copied())
            .collect();
        if pcm.len() % 2 == 1 {
            carry = pcm.pop();
        }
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

/// The tool's log: which codec libraries it found, and a few lines for the host log.
fn watch_stderr(stderr: impl Read, shared: &Shared) {
    let mut reader = BufReader::new(stderr);
    let mut logged = 0usize;
    let mut codecs = Codecs::default();
    while let Some(line) = next_line(&mut reader) {
        let line = line.as_str();
        if line.is_empty() {
            continue;
        }
        if let Ok(mut recent) = shared.recent.lock() {
            if recent.len() == KEEP_LINES {
                recent.pop_front();
            }
            recent.push_back(line.to_owned());
        }
        if codecs.line(line) {
            if let Ok(mut tool) = shared.tool.lock() {
                tool["codecs"] = codecs.json();
            }
            let mut tracker = shared.tracker();
            tracker.xhe_aac = codecs.xhe_aac;
            let _ = shared.link.status(&tracker.status(&shared.tool()));
            if codecs.aac == Some(false) {
                let _ = shared.link.log(
                    "the FAAD2 DRM library (libfaad_drm) is missing: AAC services cannot be played",
                );
            }
        } else if logged < MAX_LOGGED_LINES {
            logged += 1;
            let _ = shared.link.log(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_status_file_left_standing_goes_stale() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let (first, second) = (SystemTime::UNIX_EPOCH, SystemTime::UNIX_EPOCH + POLL);
        let mut written = Freshness::default();
        assert!(!written.stale(first, at(0)));
        assert!(!written.stale(first, at(4)));
        assert!(written.stale(first, at(5)));
        assert!(!written.stale(second, at(6)), "rewritten: current again");
    }

    #[test]
    fn a_relative_tool_path_is_made_absolute() {
        let found = locate(Some("tests/drm/fake-dream"), None, Path::new("."))
            .expect("relative to the crate directory");
        assert!(found.is_absolute(), "{}", found.display());
        assert!(found.ends_with("tests/drm/fake-dream"));
    }

    #[test]
    fn log_lines_of_the_tool_are_cut_on_character_boundaries() {
        let long = format!("{}\nnext\n", "ä".repeat(5000));
        let mut reader = BufReader::new(long.as_bytes());
        let mut lines = Vec::new();
        while let Some(line) = next_line(&mut reader) {
            lines.push(line);
        }
        assert!(lines.iter().all(|l| l.chars().count() <= MAX_LINE_CHARS));
        assert_eq!(lines.last().map(String::as_str), Some("next"));
    }

    #[test]
    fn defaults_play_audio_and_read_positive_baseband() {
        let config = Config::from_json(&Value::Null).expect("null is fine");
        assert_eq!(config, Config::default());
        let args = config.args(Path::new("/tmp/w/status.json"));
        assert_eq!(
            args.join(" "),
            "-n -c 6 -I - -O -mono --sigsrate 48000 --audsrate 48000 -i 1 --status-file /tmp/w/status.json"
        );
    }

    #[test]
    fn invert_and_mute_change_the_command_line() {
        let config =
            Config::from_json(&json!({"invert": true, "audio": false, "mlc_iterations": 3}))
                .expect("valid");
        let args = config.args(Path::new("s.json"));
        let at = |flag: &str| args.iter().position(|a| a == flag).expect(flag);
        assert_eq!(args[at("-c") + 1], "7");
        assert_eq!(args[at("-i") + 1], "3");
        assert_eq!(args[at("-m") + 1], "1");
    }

    #[test]
    fn bad_config_is_refused() {
        for bad in [
            json!({"audio": "yes"}),
            json!({"invert": 1}),
            json!({"mlc_iterations": 5}),
            json!({"mlc_iterations": -1}),
            json!({"mlc_iterations": "2"}),
            json!({"gain": 2}),
            json!([1]),
        ] {
            assert!(Config::from_json(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_tool_is_found_by_variable_path_or_plugin_dir_in_that_order() {
        let root = std::env::temp_dir().join(format!("superhet-drm-locate-{}", std::process::id()));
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
        let explicit = root.join("custom-dream");
        std::fs::write(&explicit, b"").expect("file");
        assert_eq!(none(explicit.to_str()), Ok(explicit.clone()));
        // A directory works too; a bad variable is reported but does not hide the rest.
        assert_eq!(none(on_path.to_str()), Ok(on_path.join(TOOL)));
        assert_eq!(none(Some("/nonexistent/dream")), Ok(on_path.join(TOOL)));
        let _ = std::fs::remove_dir_all(&root);

        let err = locate(Some("/nonexistent/dream"), None, &root).expect_err("missing");
        assert!(err[0].contains("/nonexistent/dream"), "{err:?}");
        assert_eq!(err.len(), 3);
    }

    #[test]
    fn codec_lines_are_recognised() {
        let mut codecs = Codecs::default();
        assert!(!codecs.line("Read pTuner = (nil)"));
        assert!(codecs.line("Got FAAD2 library"));
        assert_eq!(codecs.json()["aac"], "ready");
        assert!(codecs.line("No usable FAAD2 aac decoder library found"));
        assert_eq!(codecs.json()["aac"], "missing");
        assert!(
            codecs.line(
                "FAAD2 library without DRM support, not used (DRM needs FAAD2 2.11.4 or older)"
            )
        );
        assert_eq!(codecs.json()["aac"], "missing");
        assert!(!codecs.xhe_aac);
        assert!(codecs.line("Adding FDK codec"));
        assert!(codecs.xhe_aac);
    }
}
