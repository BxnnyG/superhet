//! The DMR / dPMR / NXDN adapter end to end: the real `superhet-plugin-adapter dsd` binary against a
//! fake host (this test speaks the framed transport over a Unix socket).
//!
//! `dsd-fme` is user-installed and never part of this repository (it carries the AMBE vocoder), so
//! the tool is a stand-in (`tests/dsd/fake-dsd-fme`, needs `python3`) that replays the recorded log
//! transcripts of `tests/dsd/transcripts` and writes a sine as "decoded voice". What is covered:
//! calls announced, played and closed; encrypted calls withheld; the tool's command line; a dying
//! tool; and the state without any tool installed (`tool.state = "missing"`, the plugin stays up).
//!
//! `the_real_tool_*` run your own `dsd-fme` on a synthetic DMR signal and are skipped unless
//! `SUPERHET_TEST_DSD_FME` names it (needs `python3` with numpy, `scripts/gen-dmr-iq.py`).

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use superhet_plugin_protocol::framed::{
    self, Frame, FrameDecoder, FrameKind, HostHello, PluginHello, SamplesHeader,
};
use superhet_plugin_protocol::{PROTOCOL_VERSION, Package};

fn plugin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/dsd")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dsd")
}

fn python3() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("python3").is_file()))
}

struct Host {
    stream: UnixStream,
    decoder: FrameDecoder,
    frames: Vec<Frame>,
}

impl Host {
    /// Read frames until `pred` holds for everything received so far.
    fn wait_for(&mut self, what: &str, secs: u64, pred: impl Fn(&[Frame]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut buf = vec![0u8; 64 * 1024];
        while !pred(&self.frames) {
            assert!(
                Instant::now() < deadline,
                "timeout waiting for {what}; events {:?}; status {:?}; logs {:?}",
                events(&self.frames),
                last_status(&self.frames),
                logs(&self.frames)
            );
            while let Some(frame) = self.decoder.next_frame().expect("frame") {
                self.frames.push(frame);
            }
            if pred(&self.frames) {
                return;
            }
            match self.stream.read(&mut buf) {
                Ok(0) => panic!(
                    "adapter closed the socket while waiting for {what}; events {:?}; logs {:?}",
                    events(&self.frames),
                    logs(&self.frames)
                ),
                Ok(n) => self.decoder.push(&buf[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(err) => panic!("read: {err}"),
            }
        }
    }

    /// Keep reading for `ms` milliseconds.
    fn drain(&mut self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        let mut buf = vec![0u8; 64 * 1024];
        while Instant::now() < until {
            match self.stream.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => self.decoder.push(&buf[..n]),
                Err(_) => {}
            }
            while let Some(frame) = self.decoder.next_frame().expect("frame") {
                self.frames.push(frame);
            }
        }
    }
}

fn payloads(frames: &[Frame], kind: FrameKind) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| f.kind == kind)
        .map(|f| serde_json::from_slice(&f.payload).expect("json"))
        .collect()
}

fn events(frames: &[Frame]) -> Vec<Value> {
    payloads(frames, FrameKind::Event)
}

fn kinds(frames: &[Frame]) -> Vec<String> {
    events(frames)
        .iter()
        .map(|e| e["type"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn logs(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f.kind == FrameKind::Log)
        .map(|f| String::from_utf8_lossy(&f.payload).into_owned())
        .collect()
}

fn statuses(frames: &[Frame]) -> Vec<Value> {
    payloads(frames, FrameKind::Status)
}

fn last_status(frames: &[Frame]) -> Option<Value> {
    statuses(frames).pop()
}

fn audio_bytes(frames: &[Frame]) -> usize {
    frames
        .iter()
        .filter(|f| f.kind == FrameKind::Audio)
        .map(|f| f.payload.len())
        .sum()
}

/// RMS of the audio (s16le) over all frames, relative to full scale.
fn audio_rms(frames: &[Frame]) -> f64 {
    let mut sum = 0.0;
    let mut n = 0usize;
    for f in frames.iter().filter(|f| f.kind == FrameKind::Audio) {
        for pair in f.payload.as_chunks::<2>().0 {
            let s = f64::from(i16::from_le_bytes(*pair)) / 32768.0;
            sum += s * s;
            n += 1;
        }
    }
    if n == 0 { 0.0 } else { (sum / n as f64).sqrt() }
}

/// Every event satisfies the shipped manifest's events schema.
fn assert_events_match_the_manifest(frames: &[Frame]) {
    let package = Package::load(&plugin_dir()).expect("plugins/dsd loads");
    let all = events(frames);
    assert!(!all.is_empty());
    for event in all {
        package
            .validator
            .check_value(event.clone())
            .unwrap_or_else(|err| panic!("{event}: {err}"));
    }
}

struct Rig {
    host: Host,
    child: Child,
    dir: PathBuf,
    feeding: Arc<AtomicBool>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.feeding.store(false, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    /// Close the socket and stdin like the host does when it stops the instance.
    fn stop(&mut self) -> ExitStatus {
        self.feeding.store(false, Ordering::SeqCst);
        let _ = self.host.stream.shutdown(std::net::Shutdown::Both);
        drop(self.child.stdin.take());
        self.wait(10)
    }

    fn wait(&mut self, secs: u64) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                return status;
            }
            assert!(Instant::now() < deadline, "the adapter does not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// How `dsd-fme` is available to the adapter.
enum Tool<'a> {
    /// The stand-in on `PATH`, replaying a transcript, with more environment.
    OnPath(&'a str, &'a [(&'a str, &'a str)]),
    /// The stand-in somewhere else, named by `SUPERHET_DSD_FME_PATH` only.
    ByVariable(&'a str),
    /// A real `dsd-fme`, fed with these samples (48 kHz s16le) in real time.
    Real(&'a Path, Vec<u8>),
    /// Not installed anywhere; `Some` sets a (wrong) `SUPERHET_DSD_FME_PATH`.
    Missing(Option<&'a str>),
}

fn start(tool: Tool, config: &str) -> Rig {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "superhet-dsd-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let socket = dir.join("plugin.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    let fake = fixtures().join("fake-dsd-fme");
    let system_path = std::env::var("PATH").unwrap_or_default();
    // The system PATH without any dsd-fme a developer may have installed (and with `stdbuf`).
    let clean_path: String = std::env::split_paths(&system_path)
        .filter(|d| !d.join("dsd-fme").is_file())
        .map(|d| d.display().to_string())
        .collect::<Vec<_>>()
        .join(":");
    let mut signal: Option<Vec<u8>> = None;
    let mut command = Command::new(env!("CARGO_BIN_EXE_superhet-plugin-adapter"));
    // The host starts plugins in their directory; a temp directory without `bin/dsd-fme` here.
    command.arg("dsd").env_clear().current_dir(&dir);
    let path = match tool {
        Tool::OnPath(transcript, env) => {
            std::os::unix::fs::symlink(&fake, bin.join("dsd-fme")).expect("symlink");
            command.env(
                "FAKE_DSD_TRANSCRIPT",
                fixtures().join("transcripts").join(transcript),
            );
            for (key, value) in env {
                command.env(key, value);
            }
            format!("{}:{clean_path}", bin.display())
        }
        Tool::ByVariable(transcript) => {
            let elsewhere = dir.join("elsewhere");
            std::fs::create_dir_all(&elsewhere).expect("dir");
            std::os::unix::fs::symlink(&fake, elsewhere.join("my-dsd")).expect("symlink");
            command.env(
                "FAKE_DSD_TRANSCRIPT",
                fixtures().join("transcripts").join(transcript),
            );
            command.env("SUPERHET_DSD_FME_PATH", elsewhere.join("my-dsd"));
            clean_path
        }
        Tool::Real(path, samples) => {
            signal = Some(samples);
            command.env("SUPERHET_DSD_FME_PATH", path);
            clean_path
        }
        Tool::Missing(variable) => {
            if let Some(variable) = variable {
                command.env("SUPERHET_DSD_FME_PATH", variable);
            }
            clean_path
        }
    };
    let child = command
        .env("PATH", path)
        .env("SUPERHET_SOCKET", &socket)
        .env("SUPERHET_CONFIG", config)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn adapter");
    let (stream, _) = listener.accept().expect("adapter connects");
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .expect("timeout");
    let mut host = Host {
        stream,
        decoder: FrameDecoder::new(),
        frames: Vec::new(),
    };
    let hello = HostHello {
        protocol: PROTOCOL_VERSION,
        plugin_id: "org.superhet.decoder.dsd".into(),
        instance_id: "i-test".into(),
        device: Some("dev0".into()),
        freq_hz: Some(438_000_000),
        config: serde_json::Value::Null,
    };
    let wire = framed::encode(FrameKind::Hello, &serde_json::to_vec(&hello).expect("json"))
        .expect("encode");
    host.stream.write_all(&wire).expect("hello");
    host.wait_for("the plugin hello", 5, |f| {
        f.iter().any(|f| f.kind == FrameKind::Hello)
    });
    let reply: PluginHello =
        serde_json::from_slice(&host.frames.remove(0).payload).expect("plugin hello");
    assert_eq!(reply.protocol, PROTOCOL_VERSION);

    // 20 ms of 48 kHz s16le per frame, like the daemon's tap chunks: 80 chunks = 40 steps of the
    // stand-in, then it goes quiet.
    let feeding = Arc::new(AtomicBool::new(true));
    {
        let mut writer = host.stream.try_clone().expect("clone");
        let feeding = Arc::clone(&feeding);
        std::thread::spawn(move || {
            let silence = [0u8; 1920];
            let live = signal.is_some();
            let mut signal = signal.iter().flat_map(|s| s.as_chunks::<1920>().0);
            let mut seq = 0u64;
            while feeding.load(Ordering::SeqCst) {
                let header = SamplesHeader {
                    seq,
                    timestamp_ns: 0,
                    tuning_epoch: 0,
                };
                let wire = framed::encode(
                    FrameKind::Samples,
                    &header.encode(signal.next().unwrap_or(&silence)),
                )
                .expect("encode");
                if writer.write_all(&wire).is_err() {
                    return;
                }
                seq += 1;
                std::thread::sleep(Duration::from_millis(if seq < 80 && !live {
                    5
                } else {
                    20
                }));
            }
        });
    }
    Rig {
        host,
        child,
        dir,
        feeding,
    }
}

/// The user's own `dsd-fme` and a synthetic signal, when `SUPERHET_TEST_DSD_FME` asks for it.
fn real_tool(kind: &str) -> Option<(PathBuf, Vec<u8>)> {
    let tool = PathBuf::from(std::env::var_os("SUPERHET_TEST_DSD_FME")?);
    let out = std::env::temp_dir().join(format!("superhet-dmr-{kind}-{}", std::process::id()));
    let done = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/gen-dmr-iq.py"))
        .arg(kind)
        .arg(&out)
        .status()
        .expect("python3");
    assert!(done.success(), "gen-dmr-iq.py");
    let samples = std::fs::read(&out).expect("samples");
    let _ = std::fs::remove_file(&out);
    Some((tool, samples))
}

/// What identifies each finished call, plus how much voice it had.
fn finished(frames: &[Frame]) -> Vec<(u64, u64, u64, bool, String, u64)> {
    events(frames)
        .iter()
        .filter(|e| e["type"] == "dsd.call.end")
        .map(|e| {
            let d = &e["data"];
            let n = |key: &str| d[key].as_u64().unwrap_or_default();
            (
                n("slot"),
                n("src"),
                n("dst"),
                d["encrypted"] == true,
                d["reason"].as_str().unwrap_or_default().to_owned(),
                n("duration_ms"),
            )
        })
        .collect()
}

fn ended(frames: &[Frame], n: usize) -> bool {
    kinds(frames)
        .iter()
        .filter(|k| *k == "dsd.call.end")
        .count()
        >= n
}

// ------------------------------------------------------------------ with a tool

#[test]
fn dmr_calls_on_both_slots_are_announced_played_and_closed() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let args = std::env::temp_dir().join(format!("superhet-dsd-args-{}", std::process::id()));
    let mut rig = start(
        Tool::OnPath(
            "dmr-two-slots.log",
            &[("FAKE_DSD_ARGS", args.to_str().expect("utf8"))],
        ),
        r#"{"protocol": "dmr"}"#,
    );
    rig.host.wait_for("both calls to end", 20, |f| ended(f, 2));
    rig.host.drain(200);
    assert_eq!(
        kinds(&rig.host.frames),
        [
            "dsd.call.start",
            "dsd.call.start",
            "dsd.call.end",
            "dsd.call.end"
        ],
        "{:?}",
        events(&rig.host.frames)
    );
    let all = events(&rig.host.frames);
    let data = |i: usize| &all[i]["data"];
    assert_eq!(
        (data(0)["slot"].as_u64(), data(0)["src"].as_u64()),
        (Some(1), Some(3_101_234))
    );
    assert_eq!(
        (data(0)["dst"].as_u64(), data(0)["group"].as_bool()),
        (Some(91), Some(true))
    );
    assert_eq!(
        (data(1)["slot"].as_u64(), data(1)["group"].as_bool()),
        (Some(2), Some(false))
    );
    assert_eq!(data(2)["reason"], "eos");
    assert!(
        data(2)["audio_ms"].as_u64().is_some_and(|ms| ms >= 80),
        "{}",
        data(2)
    );
    // Both slots were on the air at once: a status with two calls.
    assert!(
        statuses(&rig.host.frames)
            .iter()
            .any(|s| s["now"].as_array().is_some_and(|n| n.len() == 2)),
        "{:?}",
        statuses(&rig.host.frames)
    );
    // Voice reached the listener.
    assert!(
        audio_bytes(&rig.host.frames) > 8_000,
        "{}",
        audio_bytes(&rig.host.frames)
    );
    assert!(audio_rms(&rig.host.frames) > 0.05);
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["now"], serde_json::json!([]));
    assert_eq!(
        (status["calls"].as_u64(), status["tool"]["state"].as_str()),
        (Some(2), Some("ready"))
    );
    assert!(
        status["tool"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("dsd-fme"))
    );
    assert_eq!(status["last"]["src"], 2_620_001);
    assert_events_match_the_manifest(&rig.host.frames);
    // The tool got stdin as input, stdout as the voice output and the DMR frame switch.
    assert_eq!(
        std::fs::read_to_string(&args).expect("args"),
        "-i - -o - -fs -Z"
    );
    let _ = std::fs::remove_file(&args);
    assert!(rig.stop().success());
}

#[test]
fn the_real_tool_decodes_a_simplex_channel() {
    let Some((tool, samples)) = real_tool("simplex") else {
        return;
    };
    let mut rig = start(Tool::Real(&tool, samples), r#"{"protocol": "dmr"}"#);
    rig.host.wait_for("both calls", 20, |f| ended(f, 2));
    let calls = finished(&rig.host.frames);
    let who: Vec<_> = calls
        .iter()
        .map(|c| (c.0, c.1, c.2, c.3, c.4.as_str()))
        .collect();
    assert_eq!(
        who,
        [
            (1, 1_234_567, 9, false, "eos"),
            (1, 1_234_567, 7_654_321, false, "eos")
        ]
    );
    // 6 and 4 superframes of 360 ms, two headers and the terminator.
    for (call, expected) in calls.iter().zip([2_300, 1_600]) {
        assert!(call.5.abs_diff(expected) < 350, "{call:?}");
    }
    assert!(audio_rms(&rig.host.frames) > 0.01, "the voice is heard");
    // The private call follows the group call within the hang time, on the same channel.
    assert!(
        statuses(&rig.host.frames)
            .iter()
            .any(|s| { s["now"][0]["dst"] == 7_654_321 && s["now"][0]["audio"] == "heard" }),
        "{:?}",
        statuses(&rig.host.frames)
    );
    assert_events_match_the_manifest(&rig.host.frames);
}

#[test]
fn the_real_tool_follows_both_slots_of_a_repeater() {
    let Some((tool, samples)) = real_tool("repeater") else {
        return;
    };
    let mut rig = start(Tool::Real(&tool, samples), r#"{"protocol": "dmr"}"#);
    rig.host.wait_for("all calls", 20, |f| ended(f, 3));
    let calls: Vec<_> = finished(&rig.host.frames)
        .into_iter()
        .map(|c| (c.0, c.1, c.2, c.3, c.4))
        .collect();
    assert_eq!(
        calls,
        [
            (1, 1_200_001, 9001, false, "eos".to_owned()),
            (2, 1_200_002, 9002, false, "eos".to_owned()),
            (1, 1_200_003, 9001, true, "eos".to_owned()),
        ]
    );
    assert_events_match_the_manifest(&rig.host.frames);
}

#[test]
fn the_real_tool_plays_the_slot_that_is_chosen() {
    // Slot 1 hums at about 200 Hz, slot 2 at about 380 Hz; they overlap for two seconds.
    let tones = |config: &str| {
        let (tool, samples) = real_tool("repeater")?;
        let mut rig = start(Tool::Real(&tool, samples), config);
        rig.host.wait_for("all calls", 20, |f| ended(f, 3));
        rig.host.drain(300);
        assert_events_match_the_manifest(&rig.host.frames);
        Some((
            blocks_with(&rig.host.frames, 200.0),
            blocks_with(&rig.host.frames, 383.0),
        ))
    };
    let Some((one, two)) = tones(r#"{"protocol": "dmr", "voice": {"mode": "slot", "slot": 1}}"#)
    else {
        return;
    };
    assert!(one > 80 && two < 8, "slot 1: {one} and {two}");
    let (one, two) =
        tones(r#"{"protocol": "dmr", "voice": {"mode": "slot", "slot": 2}}"#).expect("tool");
    assert!(two > 80 && one < 8, "slot 2: {one} and {two}");
    let (one, two) = tones(r#"{"protocol": "dmr", "voice": {"mode": "both"}}"#).expect("tool");
    assert!(one > 80 && two > 80, "both: {one} and {two}");
}

#[test]
fn the_real_tool_reports_alias_position_and_encryption() {
    let Some((tool, samples)) = real_tool("talker") else {
        return;
    };
    let mut rig = start(Tool::Real(&tool, samples), r#"{"protocol": "dmr"}"#);
    rig.host.wait_for("both calls", 20, |f| ended(f, 2));
    let all = events(&rig.host.frames);
    let end = |src: u64| {
        all.iter()
            .find(|e| e["type"] == "dsd.call.end" && e["data"]["src"] == src)
            .map(|e| e["data"].clone())
            .expect("call")
    };
    let talker = end(1_200_001);
    assert_eq!(talker["alias"], "N0CALL Test Radio", "{talker}");
    assert_eq!(
        (&talker["emergency"], &talker["priority"], &talker["cc"]),
        (&Value::from(true), &Value::from(2), &Value::from(1))
    );
    let private = end(1_200_002);
    assert_eq!(
        (&private["encrypted"], &private["key_id"], &private["muted"]),
        (&Value::from(true), &Value::from(7), &Value::from(true)),
        "{private}"
    );
    assert!(
        all.iter()
            .any(|e| e["type"] == "dsd.position" && e["data"]["id"] == 1_200_001),
        "{all:?}"
    );
    assert_events_match_the_manifest(&rig.host.frames);
}

#[test]
fn the_real_tool_reports_data_and_control_signalling() {
    let Some((tool, samples)) = real_tool("data") else {
        return;
    };
    let mut rig = start(Tool::Real(&tool, samples), r#"{"protocol": "dmr"}"#);
    let wanted = |f: &[Frame]| {
        [
            "dsd.site",
            "dsd.grant",
            "dsd.data",
            "dsd.message",
            "dsd.position",
        ]
        .iter()
        .all(|k| kinds(f).iter().any(|seen| seen == k))
    };
    rig.host.wait_for("every kind of signalling", 20, wanted);
    rig.host.drain(1500);
    let all = events(&rig.host.frames);
    let message = all
        .iter()
        .find(|e| e["type"] == "dsd.message")
        .expect("message");
    assert_eq!(
        (&message["data"]["src"], &message["data"]["text"]),
        (
            &Value::from(1_200_001),
            &Value::from("Hello from the synthetic repeater")
        )
    );
    assert!(
        !kinds(&rig.host.frames)
            .iter()
            .any(|k| k == "dsd.call.start")
    );
    // What a message says is never read as a line of the log.
    let forged = "Sync: +DMR [slot1] slot2 | Color Code=09 | TLC";
    rig.host.wait_for("the second message", 20, |f| {
        events(f).iter().any(|e| e["data"]["text"] == forged)
    });
    rig.host.drain(1500);
    assert!(
        !kinds(&rig.host.frames)
            .iter()
            .any(|k| k.starts_with("dsd.call."))
    );
    assert!(
        events(&rig.host.frames)
            .iter()
            .any(|e| e["type"] == "dsd.grant"
                && e["data"]["dst"] == 9002
                && e["data"]["group"] == true),
        "a broadcast grant is for a group: {all:?}"
    );
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["messages"], 2);
    assert!(
        status["ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().all(|e| e["id"] != 9002 || e["kind"] == "group")),
        "{status}"
    );
    assert_events_match_the_manifest(&rig.host.frames);
}

#[test]
fn an_encrypted_call_is_flagged_and_its_audio_withheld() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::OnPath("dmr-encrypted.log", &[]), "null");
    rig.host.wait_for("the call to end", 20, |f| ended(f, 1));
    rig.host.drain(200);
    let all = events(&rig.host.frames);
    let end = &all[1]["data"];
    assert_eq!(all[1]["type"], "dsd.call.end");
    assert_eq!(
        (end["encrypted"].as_bool(), end["algorithm"].as_str()),
        (Some(true), Some("0x21"))
    );
    assert_eq!(end["muted"], true);
    // Three steps of voice, 120 ms: only what came before the algorithm was known may play.
    let audio_ms = end["audio_ms"].as_u64().expect("audio_ms");
    assert!(audio_ms < 120, "{audio_ms} ms played of an encrypted call");
    assert_events_match_the_manifest(&rig.host.frames);
    assert!(rig.stop().success());
}

#[test]
fn encrypted_audio_plays_when_muting_is_switched_off() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath("dmr-encrypted.log", &[]),
        r#"{"mute_encrypted": false}"#,
    );
    rig.host.wait_for("the call to end", 20, |f| ended(f, 1));
    rig.host.drain(200);
    let end = &events(&rig.host.frames)[1]["data"];
    assert_eq!(end["audio_ms"], 120);
    assert!(end.get("muted").is_none());
    assert!(rig.stop().success());
}

#[test]
fn a_vanished_transmitter_ends_the_call_by_timeout() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::OnPath("nxdn-and-dpmr.log", &[]), "null");
    rig.host.wait_for("both calls to end", 20, |f| ended(f, 2));
    let all = events(&rig.host.frames);
    assert_eq!(all[1]["data"]["reason"], "eos");
    assert_eq!(all[2]["data"]["mode"], "dpmr");
    assert_eq!(all[3]["data"]["reason"], "lost");
    assert_events_match_the_manifest(&rig.host.frames);
    assert!(rig.stop().success());
}

#[test]
fn without_audio_the_tool_gets_no_output_device_and_events_still_flow() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let args = std::env::temp_dir().join(format!("superhet-dsd-noaudio-{}", std::process::id()));
    let mut rig = start(
        Tool::OnPath(
            "dmr-two-slots.log",
            &[("FAKE_DSD_ARGS", args.to_str().expect("utf8"))],
        ),
        r#"{"audio": false, "protocol": "nxdn"}"#,
    );
    // The NXDN-only instance ignores the DMR transcript entirely; nothing may come out.
    rig.host.drain(1500);
    assert!(events(&rig.host.frames).is_empty());
    assert_eq!(audio_bytes(&rig.host.frames), 0);
    assert_eq!(
        std::fs::read_to_string(&args).expect("args"),
        "-i - -o null -fn -Z"
    );
    let _ = std::fs::remove_file(&args);
    assert!(rig.stop().success());
}

#[test]
fn the_tool_can_be_named_by_the_environment_variable_alone() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::ByVariable("dmr-two-slots.log"), "null");
    rig.host.wait_for("both calls to end", 20, |f| ended(f, 2));
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["tool"]["state"], "ready");
    assert!(
        status["tool"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("my-dsd"))
    );
    assert!(rig.stop().success());
}

#[test]
fn a_dying_tool_fails_the_plugin_so_the_host_restarts_it() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath("dmr-two-slots.log", &[("FAKE_DSD_DIE", "1")]),
        "null",
    );
    let status = rig.wait(20);
    assert!(!status.success(), "{status:?}");
}

#[test]
fn a_tool_that_stops_reading_does_not_hang_the_stop() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath("dmr-two-slots.log", &[("FAKE_DSD_DEAF", "1")]),
        "null",
    );
    // 96 kB/s and more of samples fill the pipe to the tool within this.
    rig.host.drain(3000);
    assert!(rig.stop().success());
}

// ------------------------------------------------------------------ which slot is heard

/// The share of the audio (48 kHz s16le mono) that is a tone of `hz`, by the Goertzel sum over
/// blocks of 20 ms: how many of them carry it.
fn blocks_with(frames: &[Frame], hz: f64) -> usize {
    let samples: Vec<f64> = frames
        .iter()
        .filter(|f| f.kind == FrameKind::Audio)
        .flat_map(|f| f.payload.as_chunks::<2>().0)
        .map(|p| f64::from(i16::from_le_bytes(*p)) / 32768.0)
        .collect();
    let coefficient = 2.0 * (std::f64::consts::TAU * hz / 48_000.0).cos();
    samples
        .as_chunks::<960>()
        .0
        .iter()
        .filter(|block| {
            let (mut a, mut b) = (0.0, 0.0);
            for v in *block {
                (a, b) = (v + coefficient * a - b, a);
            }
            let magnitude = (a * a + b * b - coefficient * a * b).max(0.0).sqrt();
            magnitude / 480.0 > 0.1
        })
        .count()
}

/// Play a transcript of two calls to its end; how much of each slot's tone came out.
fn heard(transcript: &str, config: &str) -> (usize, usize, Rig) {
    let mut rig = start(Tool::OnPath(transcript, &[]), config);
    rig.host.wait_for("both calls to end", 20, |f| ended(f, 2));
    rig.host.drain(300);
    let tones = (
        blocks_with(&rig.host.frames, 440.0),
        blocks_with(&rig.host.frames, 880.0),
    );
    (tones.0, tones.1, rig)
}

fn audio_members(frames: &[Frame]) -> Vec<Value> {
    statuses(frames)
        .into_iter()
        .map(|s| s["audio"].clone())
        .collect()
}

#[test]
fn auto_hears_the_first_call_and_keeps_off_the_other_slot() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let (one, two, mut rig) = heard("dmr-both.log", "null");
    // 20 steps of 40 ms; slot 2 goes on for 400 ms after slot 1, within the hang time.
    assert!(one >= 30 && two <= 1, "slot 1: {one}, slot 2: {two}");
    assert!(
        audio_members(&rig.host.frames)
            .iter()
            .any(|a| a["mode"] == "auto" && a["slot"] == 1),
        "{:?}",
        audio_members(&rig.host.frames)
    );
    assert!(
        statuses(&rig.host.frames)
            .iter()
            .any(|s| { s["now"][0]["audio"] == "heard" && s["now"][1]["audio"] == "not-selected" })
    );
    assert_events_match_the_manifest(&rig.host.frames);
    assert!(rig.stop().success());
}

#[test]
fn a_chosen_slot_or_both_are_heard() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let (one, two, _rig) = heard("dmr-both.log", r#"{"voice": {"mode": "slot", "slot": 2}}"#);
    assert!(two >= 30 && one <= 1, "slot 1: {one}, slot 2: {two}");
    let (one, two, _rig) = heard("dmr-both.log", r#"{"voice": {"mode": "both"}}"#);
    assert!(one >= 30 && two >= 30, "slot 1: {one}, slot 2: {two}");
    let (one, two, _rig) = heard(
        "dmr-both.log",
        r#"{"voice": {"mode": "both", "blocked": [9001]}}"#,
    );
    assert!(two >= 30 && one <= 1, "slot 1: {one}, slot 2: {two}");
}

#[test]
fn an_encrypted_slot_is_withheld_while_the_other_one_plays() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let config = r#"{"voice": {"mode": "both"}}"#;
    let (one, two, mut rig) = heard("dmr-both-encrypted.log", config);
    assert!(one >= 30 && two <= 1, "slot 1: {one}, slot 2: {two}");
    let ends: Vec<Value> = events(&rig.host.frames)
        .into_iter()
        .filter(|e| e["type"] == "dsd.call.end")
        .collect();
    assert_eq!(ends[1]["data"]["muted"], true, "{ends:?}");
    assert!(rig.stop().success());
}

fn send(rig: &mut Rig, message: &str) {
    let wire = framed::encode(FrameKind::Control, message.as_bytes()).expect("encode");
    rig.host.stream.write_all(&wire).expect("control");
}

#[test]
fn the_selection_changes_while_running_and_a_retune_resets() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::Missing(None), "null");
    rig.host
        .wait_for("a status", 5, |f| last_status(f).is_some());
    send(&mut rig, r#"{"cmd": "voice", "mode": "slot", "slot": 2}"#);
    rig.host.wait_for("the new selection", 5, |f| {
        last_status(f).is_some_and(|s| s["audio"]["selected_slot"] == 2)
    });
    drop(rig);

    // A tool that stays quiet after the start of a call.
    let mut rig = start(Tool::OnPath("dmr-both.log", &[]), "null");
    rig.host.wait_for("a call", 20, |f| !events(f).is_empty());
    send(&mut rig, r#"{"cmd": "tuned", "freq_hz": 439000000}"#);
    rig.host.wait_for("the reset", 5, |f| {
        ended(f, 1)
            && statuses(f)
                .iter()
                .any(|s| s["calls"] == 0 && s["timeline"] == serde_json::json!([]))
    });
    let end = events(&rig.host.frames)
        .into_iter()
        .find(|e| e["type"] == "dsd.call.end")
        .expect("end");
    assert_eq!(end["data"]["reason"], "lost");
    assert!(rig.stop().success());
}

#[test]
fn a_run_of_terminators_does_not_hold_up_the_next_call() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let started = std::time::Instant::now();
    let mut rig = start(Tool::OnPath("dmr-terminators.log", &[]), "null");
    rig.host
        .wait_for("the call after them", 20, |f| !events(f).is_empty());
    // 100 terminators of 80 ms each would be 8 s.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(rig.stop().success());
}

// ------------------------------------------------------------------ without a tool

#[test]
fn a_missing_tool_is_reported_in_the_status_and_the_plugin_stays_up() {
    let mut rig = start(Tool::Missing(None), "null");
    rig.host.wait_for("the missing-tool status", 5, |f| {
        last_status(f).is_some_and(|s| s["tool"]["state"] == "missing")
    });
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["now"], serde_json::json!([]));
    assert_eq!(status["calls"], 0);
    let tool = &status["tool"];
    assert_eq!(tool["name"], "dsd-fme");
    assert!(
        tool["message"]
            .as_str()
            .is_some_and(|m| m.contains("docs/plugins-dsd.md"))
    );
    let searched = tool["searched"].as_array().expect("searched");
    assert!(
        searched
            .iter()
            .any(|s| s.as_str().is_some_and(|s| s.contains("PATH"))),
        "{searched:?}"
    );
    assert!(
        searched
            .iter()
            .any(|s| s.as_str().is_some_and(|s| s.ends_with("bin/dsd-fme"))),
        "{searched:?}"
    );
    assert!(
        logs(&rig.host.frames)
            .iter()
            .any(|l| l.contains("dsd-fme is not installed")),
        "{:?}",
        logs(&rig.host.frames)
    );
    // It does not exit (the supervisor would restart it in a loop), takes the samples the host
    // sends without a sound and ends cleanly when asked.
    rig.host.drain(1200);
    assert!(
        rig.child.try_wait().expect("wait").is_none(),
        "the plugin ended"
    );
    assert!(events(&rig.host.frames).is_empty());
    assert_eq!(audio_bytes(&rig.host.frames), 0);
    assert!(rig.stop().success());
}

#[test]
fn a_wrong_path_variable_is_named_in_the_report() {
    let mut rig = start(Tool::Missing(Some("/nonexistent/dsd-fme")), "null");
    rig.host.wait_for("the missing-tool status", 5, |f| {
        last_status(f).is_some_and(|s| s["tool"]["state"] == "missing")
    });
    let status = last_status(&rig.host.frames).expect("status");
    let searched = status["tool"]["searched"].as_array().expect("searched");
    assert!(
        searched.iter().any(|s| s
            .as_str()
            .is_some_and(|s| s.contains("SUPERHET_DSD_FME_PATH=/nonexistent/dsd-fme"))),
        "{searched:?}"
    );
    assert!(rig.stop().success());
}

#[test]
fn an_unknown_config_key_is_refused_at_start() {
    let dir = std::env::temp_dir().join(format!("superhet-dsd-cfg-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let status = Command::new(env!("CARGO_BIN_EXE_superhet-plugin-adapter"))
        .arg("dsd")
        .env_clear()
        .env("SUPERHET_SOCKET", dir.join("none.sock"))
        .env("SUPERHET_CONFIG", r#"{"gain": 3}"#)
        .stdin(Stdio::null())
        .output()
        .expect("run");
    assert_eq!(status.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&status.stderr).contains("unknown config key"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_manifest_is_valid_framed_with_audio_and_asks_for_the_users_own_tool() {
    let package = superhet_plugin_protocol::contract::check_static(&plugin_dir())
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    let manifest = &package.manifest;
    assert!(
        !manifest.is_exclusive(),
        "the plugin taps a VFO, it does not claim the device"
    );
    let audio = manifest.output.audio.as_ref().expect("audio output");
    assert_eq!((audio.sample_rate, audio.channels), (48_000, 1));
    let input = manifest.input.as_ref().expect("input");
    assert_eq!(input.sample_rate, 48_000);
    let notice = &manifest
        .install
        .as_ref()
        .expect("install")
        .acknowledge
        .as_ref()
        .expect("notice")
        .text;
    assert!(notice.contains("install yourself"), "{notice}");
    assert!(notice.contains("AMBE"));
}
