//! Shared by the DRM adapter tests: a fake plugin host that speaks the framed transport over a
//! Unix socket, and the helpers to read what the adapter sent.

#![allow(dead_code)]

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

pub fn plugin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/drm")
}

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/drm")
}

pub fn python3() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("python3").is_file()))
}

pub struct Host {
    pub stream: UnixStream,
    decoder: FrameDecoder,
    pub frames: Vec<Frame>,
}

impl Host {
    /// Read frames until `pred` holds for everything received so far.
    pub fn wait_for(&mut self, what: &str, secs: u64, pred: impl Fn(&[Frame]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut buf = vec![0u8; 64 * 1024];
        while !pred(&self.frames) {
            assert!(
                Instant::now() < deadline,
                "timeout waiting for {what}; events {:?}; status {:?}; logs {:?}",
                kinds(&self.frames),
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
                    kinds(&self.frames),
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
    pub fn drain(&mut self, ms: u64) {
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

pub fn payloads(frames: &[Frame], kind: FrameKind) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| f.kind == kind)
        .map(|f| serde_json::from_slice(&f.payload).expect("json"))
        .collect()
}

pub fn events(frames: &[Frame]) -> Vec<Value> {
    payloads(frames, FrameKind::Event)
}

pub fn kinds(frames: &[Frame]) -> Vec<String> {
    events(frames)
        .iter()
        .map(|e| e["type"].as_str().unwrap_or_default().to_owned())
        .collect()
}

pub fn logs(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f.kind == FrameKind::Log)
        .map(|f| String::from_utf8_lossy(&f.payload).into_owned())
        .collect()
}

pub fn last_status(frames: &[Frame]) -> Option<Value> {
    payloads(frames, FrameKind::Status).pop()
}

pub fn audio_bytes(frames: &[Frame]) -> usize {
    frames
        .iter()
        .filter(|f| f.kind == FrameKind::Audio)
        .map(|f| f.payload.len())
        .sum()
}

/// RMS of the audio (s16le) over all frames, relative to full scale.
pub fn audio_rms(frames: &[Frame]) -> f64 {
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
pub fn assert_events_match_the_manifest(frames: &[Frame]) {
    let package = Package::load(&plugin_dir()).expect("plugins/drm loads");
    let all = events(frames);
    assert!(!all.is_empty());
    for event in all {
        package
            .validator
            .check_value(event.clone())
            .unwrap_or_else(|err| panic!("{event}: {err}"));
    }
}

pub struct Rig {
    pub host: Host,
    pub child: Child,
    pub dir: PathBuf,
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
    pub fn stop(&mut self) -> ExitStatus {
        self.feeding.store(false, Ordering::SeqCst);
        let _ = self.host.stream.shutdown(std::net::Shutdown::Both);
        drop(self.child.stdin.take());
        self.wait(10)
    }

    pub fn wait(&mut self, secs: u64) -> ExitStatus {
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

/// How `dream` is available to the adapter.
pub enum Tool<'a> {
    /// The stand-in on `PATH`, replaying a status file, with more environment.
    OnPath(&'a str, &'a [(&'a str, &'a str)]),
    /// The stand-in somewhere else, named by `SUPERHET_DREAM_PATH` only.
    ByVariable(&'a str),
    /// Not installed anywhere; `Some` sets a (wrong) `SUPERHET_DREAM_PATH`.
    Missing(Option<&'a str>),
    /// The real Dream: the system `PATH` as it is, and `SUPERHET_DREAM_PATH` when it is set.
    Real,
}

/// What the fake host sends as the VFO's baseband.
pub enum Feed {
    /// Zeros, forever.
    Silence,
    /// The recording (cs16, 48 kHz) once at real time, then zeros.
    Recording(Vec<u8>),
}

pub fn start(tool: Tool, config: &str) -> Rig {
    start_with(tool, config, Feed::Silence)
}

pub fn start_with(tool: Tool, config: &str, feed: Feed) -> Rig {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "superhet-drm-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let socket = dir.join("plugin.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    // The adapter's own temp directories go below this one, so the test can look into it.
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).expect("tmp dir");
    let fake = fixtures().join("fake-dream");
    let system_path = std::env::var("PATH").unwrap_or_default();
    // The system PATH without any dream a developer may have installed (and with `stdbuf`).
    let clean_path: String = std::env::split_paths(&system_path)
        .filter(|d| !d.join("dream").is_file())
        .map(|d| d.display().to_string())
        .collect::<Vec<_>>()
        .join(":");
    let mut command = Command::new(env!("CARGO_BIN_EXE_superhet-plugin-adapter"));
    // The host starts plugins in their directory; a temp directory without `bin/dream` here.
    command
        .arg("drm")
        .env_clear()
        .env("TMPDIR", &tmp)
        .env("SUPERHET_INSTANCE_ID", "i-test")
        .current_dir(&dir);
    let status_dir = fixtures().join("status");
    let path = match tool {
        Tool::OnPath(status, env) => {
            std::os::unix::fs::symlink(&fake, bin.join("dream")).expect("symlink");
            command.env("FAKE_DREAM_STATUS", status_dir.join(status));
            for (key, value) in env {
                command.env(key, value);
            }
            format!("{}:{clean_path}", bin.display())
        }
        Tool::ByVariable(status) => {
            let elsewhere = dir.join("elsewhere");
            std::fs::create_dir_all(&elsewhere).expect("dir");
            std::os::unix::fs::symlink(&fake, elsewhere.join("my-dream")).expect("symlink");
            command.env("FAKE_DREAM_STATUS", status_dir.join(status));
            command.env("SUPERHET_DREAM_PATH", elsewhere.join("my-dream"));
            clean_path
        }
        Tool::Missing(variable) => {
            if let Some(variable) = variable {
                command.env("SUPERHET_DREAM_PATH", variable);
            }
            clean_path
        }
        Tool::Real => {
            if let Some(variable) = std::env::var_os("SUPERHET_DREAM_PATH") {
                command.env("SUPERHET_DREAM_PATH", variable);
            }
            // A Dream built outside the system's library directories (as the developer's) finds
            // its libraries the usual way.
            if let Some(variable) = std::env::var_os("LD_LIBRARY_PATH") {
                command.env("LD_LIBRARY_PATH", variable);
            }
            system_path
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
        plugin_id: "org.superhet.decoder.drm".into(),
        instance_id: "i-test".into(),
        device: Some("dev0".into()),
        freq_hz: Some(6_075_000),
        config: Value::Null,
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

    // 20 ms of 48 kHz cs16 per frame, like the daemon's tap chunks.
    let feeding = Arc::new(AtomicBool::new(true));
    {
        let mut writer = host.stream.try_clone().expect("clone");
        let feeding = Arc::clone(&feeding);
        std::thread::spawn(move || {
            let silence = vec![0u8; 960 * 4];
            let recording = match feed {
                Feed::Silence => Vec::new(),
                Feed::Recording(data) => data,
            };
            let mut chunks = recording.chunks(960 * 4);
            let mut seq = 0u64;
            while feeding.load(Ordering::SeqCst) {
                let chunk = chunks.next().unwrap_or(&silence);
                let header = SamplesHeader {
                    seq,
                    timestamp_ns: 0,
                    tuning_epoch: 0,
                };
                let wire =
                    framed::encode(FrameKind::Samples, &header.encode(chunk)).expect("encode");
                if writer.write_all(&wire).is_err() {
                    return;
                }
                seq += 1;
                std::thread::sleep(Duration::from_millis(20));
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

pub fn count(frames: &[Frame], kind: &str) -> usize {
    kinds(frames).iter().filter(|k| *k == kind).count()
}
