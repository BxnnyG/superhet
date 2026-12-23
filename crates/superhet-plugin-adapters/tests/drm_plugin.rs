//! The DRM adapter end to end: the real `superhet-plugin-adapter drm` binary against a fake host
//! (this test speaks the framed transport over a Unix socket).
//!
//! The tool is a stand-in (`tests/drm/fake-dream`, needs `python3`) that replays recorded status
//! snapshots (`tests/drm/status/*.jsonl`) and writes a sine as "decoded audio"; the real Dream is
//! covered by `tests/drm_golden.rs` when it is installed. What is covered here: the events of a
//! station coming and going, the status document, audio, samples reaching the tool, its command
//! line and private working directory, a dying tool, a Dream without the status interface, and
//! the state without any tool installed (`tool.state = "missing"`, the plugin stays up).

#[path = "drm/harness.rs"]
mod harness;

use std::path::Path;
use std::process::{Command, Stdio};

use harness::*;
use serde_json::json;
use superhet_plugin_protocol::framed::FrameKind;
// ------------------------------------------------------------------ with a tool

#[test]
fn a_station_comes_is_announced_and_played_and_goes() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let scratch = std::env::temp_dir().join(format!("superhet-drm-args-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&scratch);
    let args = scratch.join("args");
    let stdin = scratch.join("stdin");
    let mut rig = start(
        Tool::OnPath(
            "station.jsonl",
            &[
                ("FAKE_DREAM_ARGS", args.to_str().expect("utf8")),
                ("FAKE_DREAM_STDIN", stdin.to_str().expect("utf8")),
            ],
        ),
        "null",
    );
    // The lock is lost again once the transcript's long run without signal is over.
    rig.host
        .wait_for("the lock to be lost", 40, |f| count(f, "drm.signal") >= 2);
    rig.host.drain(200);
    assert_eq!(
        kinds(&rig.host.frames),
        [
            "drm.signal",
            "drm.mode",
            "drm.service",
            "drm.text",
            "drm.text",
            "drm.signal"
        ],
        "{:?}",
        events(&rig.host.frames)
    );
    let all = events(&rig.host.frames);
    let data = |i: usize| &all[i]["data"];
    assert_eq!(data(0)["locked"], true);
    assert_eq!(data(0)["mode"], "B");
    assert_eq!(data(0)["bandwidth_khz"], 10.0);
    assert_eq!(
        (
            data(1)["robustness"].as_str(),
            data(1)["bandwidth_khz"].as_f64(),
            data(1)["msc_mode"].as_str(),
            data(1)["sdc_mode"].as_str()
        ),
        (Some("B"), Some(10.0), Some("64-QAM"), Some("16-QAM"))
    );
    assert_eq!(
        (
            data(2)["id"].as_str(),
            data(2)["label"].as_str(),
            data(2)["codec"].as_str(),
            data(2)["playable"].as_bool()
        ),
        (Some("4D2"), Some("Superhet Test"), Some("AAC"), Some(true))
    );
    assert_eq!(data(2)["bitrate_kbps"], 20.96);
    assert_eq!(data(3)["text"], "Superhet DRM test broadcast");
    assert_eq!(data(3)["label"], "Superhet Test");
    assert_eq!(data(4)["text"], "Next: the news at ten");
    assert_eq!(data(5)["locked"], false);
    assert_events_match_the_manifest(&rig.host.frames);

    // The audio reached the listener while the multiplex decoded.
    assert!(
        audio_bytes(&rig.host.frames) > 40_000,
        "{}",
        audio_bytes(&rig.host.frames)
    );
    assert!(audio_rms(&rig.host.frames) > 0.05);
    // The status document held the station while it was on the air.
    let during = payloads(&rig.host.frames, FrameKind::Status)
        .into_iter()
        .find(|s| s["locked"] == true && s["text"] == "Next: the news at ten")
        .expect("a status with the second text");
    assert_eq!(during["services"][0]["label"], "Superhet Test");
    assert_eq!(during["signal"]["snr_db"], 33.0);
    assert_eq!(during["mode"]["bandwidth_khz"], 10.0);
    assert_eq!(during["stages"]["msc"], "ok");
    assert_eq!(during["time_utc"], "2026-12-22T19:30");
    assert_eq!(during["tool"]["state"], "ready");
    assert_eq!(during["tool"]["codecs"]["aac"], "ready");
    // ... and is empty again afterwards.
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(
        (&status["locked"], &status["services"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(status["announced_services"], 1);

    // The tool: console mode, baseband on stdin at 0 Hz IF, mono audio on stdout, its status file
    // inside a private working directory that is also its HOME.
    let recorded = std::fs::read_to_string(&args).expect("args");
    let mut lines = recorded.lines();
    let command_line = lines.next().expect("command line");
    assert!(
        command_line.starts_with(
            "-n -c 6 -I - -O -mono --sigsrate 48000 --audsrate 48000 -i 1 --status-file "
        ),
        "{command_line}"
    );
    let (cwd, home) = (lines.next().expect("cwd"), lines.next().expect("home"));
    assert_eq!(cwd, home);
    assert!(
        cwd.contains("superhet-drm-i-test-")
            && Path::new(cwd).starts_with(rig.dir.join("tmp"))
            && !Path::new(cwd).starts_with(rig.dir.join("bin")),
        "{cwd}"
    );
    assert!(
        command_line.ends_with(&format!("{cwd}/status.json")),
        "{command_line}"
    );
    // The samples of the host arrived (a multiple of the 3840 bytes of a chunk is not guaranteed
    // by the pipe, so only the order of magnitude).
    let received: u64 = std::fs::read_to_string(&stdin)
        .expect("stdin count")
        .trim()
        .parse()
        .expect("number");
    assert!(received > 100_000, "{received} bytes reached the tool");
    let _ = std::fs::remove_dir_all(&scratch);

    // Stopping removes the working directory again.
    assert!(rig.stop().success());
    assert!(!Path::new(cwd).exists(), "{cwd} is still there");
}

#[test]
fn an_xhe_aac_service_without_the_codec_is_flagged_not_playable() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::OnPath("xhe-aac.jsonl", &[]), "null");
    rig.host
        .wait_for("the service", 20, |f| count(f, "drm.service") >= 1);
    rig.host.drain(100);
    let all = events(&rig.host.frames);
    let service = all
        .iter()
        .find(|e| e["type"] == "drm.service")
        .expect("service");
    assert_eq!(service["data"]["codec"], "xHE-AAC");
    assert_eq!(service["data"]["playable"], false);
    let mode = all.iter().find(|e| e["type"] == "drm.mode").expect("mode");
    assert_eq!(
        (
            mode["data"]["robustness"].as_str(),
            mode["data"]["bandwidth_khz"].as_f64()
        ),
        (Some("A"), Some(18.0))
    );
    assert_events_match_the_manifest(&rig.host.frames);
    assert!(rig.stop().success());
}

#[test]
fn the_tool_s_codec_report_reaches_the_status() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath(
            "xhe-aac.jsonl",
            &[(
                "FAKE_DREAM_STDERR",
                "No usable FAAD2 aac decoder library found\nAdding FDK codec",
            )],
        ),
        "null",
    );
    rig.host.wait_for("the codec status", 10, |f| {
        last_status(f).is_some_and(|s| s["tool"]["codecs"]["xhe_aac"] == true)
    });
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["tool"]["codecs"]["aac"], "missing");
    assert!(
        logs(&rig.host.frames)
            .iter()
            .any(|l| l.contains("libfaad_drm")),
        "{:?}",
        logs(&rig.host.frames)
    );
    // The fdk codec is there, so the xHE-AAC service plays.
    rig.host
        .wait_for("the service", 20, |f| count(f, "drm.service") >= 1);
    let all = events(&rig.host.frames);
    let service = all
        .iter()
        .find(|e| e["type"] == "drm.service")
        .expect("service");
    assert_eq!(service["data"]["playable"], true);
    assert!(rig.stop().success());
}

#[test]
fn without_audio_the_tool_is_muted_and_events_still_flow() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let scratch = std::env::temp_dir().join(format!("superhet-drm-mute-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&scratch);
    let args = scratch.join("args");
    let mut rig = start(
        Tool::OnPath(
            "station.jsonl",
            &[("FAKE_DREAM_ARGS", args.to_str().expect("utf8"))],
        ),
        r#"{"audio": false, "invert": true, "mlc_iterations": 2}"#,
    );
    rig.host
        .wait_for("the service", 20, |f| count(f, "drm.service") >= 1);
    rig.host.drain(300);
    assert_eq!(audio_bytes(&rig.host.frames), 0);
    let recorded = std::fs::read_to_string(&args).expect("args");
    let line = recorded.lines().next().expect("command line");
    assert!(line.contains("-c 7 "), "{line}");
    assert!(line.contains("-i 2 "), "{line}");
    assert!(line.ends_with("-m 1") || line.contains(" -m 1"), "{line}");
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(rig.stop().success());
}

#[test]
fn the_tool_can_be_named_by_the_environment_variable_alone() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::ByVariable("station.jsonl"), "null");
    rig.host
        .wait_for("the lock", 20, |f| count(f, "drm.signal") >= 1);
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["tool"]["state"], "ready");
    assert!(
        status["tool"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("my-dream"))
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
        Tool::OnPath("xhe-aac.jsonl", &[("FAKE_DREAM_DIE", "1")]),
        "null",
    );
    let status = rig.wait(30);
    assert!(!status.success(), "{status:?}");
}

#[test]
fn a_dream_without_the_status_interface_is_reported_not_run() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath("station.jsonl", &[("FAKE_DREAM_OLD", "1")]),
        "null",
    );
    rig.host.wait_for("the unsupported status", 10, |f| {
        last_status(f).is_some_and(|s| s["tool"]["state"] == "unsupported")
    });
    let tool = last_status(&rig.host.frames).expect("status")["tool"].clone();
    assert!(
        tool["detail"]
            .as_str()
            .is_some_and(|d| d.contains("--status-file")),
        "{tool}"
    );
    assert!(
        tool["message"]
            .as_str()
            .is_some_and(|m| m.contains("docs/plugins-drm.md"))
    );
    // Like a missing tool: it stays up and quiet.
    rig.host.drain(800);
    assert!(rig.child.try_wait().expect("wait").is_none());
    assert!(events(&rig.host.frames).is_empty());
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
    assert_eq!(status["locked"], false);
    assert_eq!(status["services"], json!([]));
    let tool = &status["tool"];
    assert_eq!(tool["name"], "dream");
    assert!(
        tool["message"]
            .as_str()
            .is_some_and(|m| m.contains("docs/plugins-drm.md"))
    );
    let searched = tool["searched"].as_array().expect("searched");
    assert!(
        searched
            .iter()
            .any(|s| s.as_str().is_some_and(|s| s.ends_with("bin/dream"))),
        "{searched:?}"
    );
    assert!(
        logs(&rig.host.frames)
            .iter()
            .any(|l| l.contains("dream is not installed")),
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
    let mut rig = start(Tool::Missing(Some("/nonexistent/dream")), "null");
    rig.host.wait_for("the missing-tool status", 5, |f| {
        last_status(f).is_some_and(|s| s["tool"]["state"] == "missing")
    });
    let status = last_status(&rig.host.frames).expect("status");
    let searched = status["tool"]["searched"].as_array().expect("searched");
    assert!(
        searched.iter().any(|s| s
            .as_str()
            .is_some_and(|s| s.contains("SUPERHET_DREAM_PATH=/nonexistent/dream"))),
        "{searched:?}"
    );
    assert!(rig.stop().success());
}

#[test]
fn an_unknown_config_key_is_refused_at_start() {
    let dir = std::env::temp_dir().join(format!("superhet-drm-cfg-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let status = Command::new(env!("CARGO_BIN_EXE_superhet-plugin-adapter"))
        .arg("drm")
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
fn the_manifest_is_valid_framed_with_complex_input_and_audio_output() {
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
    assert_eq!(format!("{:?}", input.kind).to_lowercase(), "iq");
    assert_eq!(format!("{:?}", input.format).to_lowercase(), "cs16");
    let notice = &manifest
        .install
        .as_ref()
        .expect("install")
        .acknowledge
        .as_ref()
        .expect("notice")
        .text;
    assert!(notice.contains("fdk-aac"), "{notice}");
}

#[test]
fn a_label_with_garbled_bytes_still_reaches_the_status() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(Tool::OnPath("bad-bytes.jsonl", &[]), "null");
    rig.host
        .wait_for("the service", 20, |f| count(f, "drm.service") >= 1);
    let all = events(&rig.host.frames);
    let label = all
        .iter()
        .find(|e| e["type"] == "drm.service")
        .and_then(|e| e["data"]["label"].as_str())
        .expect("label");
    assert_eq!(label, "Radio \u{fffd}\u{1}");
    assert!(rig.stop().success());
}

#[test]
fn a_status_file_that_stops_being_written_loses_the_lock() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath("xhe-aac.jsonl", &[("FAKE_DREAM_STALL", "1")]),
        "null",
    );
    rig.host
        .wait_for("the lock to be lost", 30, |f| count(f, "drm.signal") >= 2);
    let all = events(&rig.host.frames);
    let last = all
        .iter()
        .rfind(|e| e["type"] == "drm.signal")
        .expect("signal event");
    assert_eq!(last["data"]["locked"], false);
    rig.host.drain(200);
    let status = last_status(&rig.host.frames).expect("status");
    assert_eq!(status["locked"], false);
    assert!(rig.stop().success());
}

#[test]
fn a_tool_that_stops_reading_does_not_hang_the_stop() {
    if !python3() {
        eprintln!("SKIP: python3 is not installed");
        return;
    }
    let mut rig = start(
        Tool::OnPath("station.jsonl", &[("FAKE_DREAM_DEAF", "1")]),
        "null",
    );
    // 192 kB/s of samples fill the pipe to the tool well within this.
    rig.host.drain(3000);
    assert!(rig.stop().success());
}
