//! Golden test of the dsd-fme log parser and the call tracker: transcripts of the tool's log
//! (`tests/dsd/transcripts/*.log`) must give exactly the events in the matching `*.expected.json`,
//! and every event must satisfy the events schema of `plugins/dsd`.
//!
//! `dmr-simplex`, `dmr-repeater`, `dmr-talker` and `dmr-data` are captured from a real dsd-fme that
//! was fed with `scripts/gen-dmr-iq.py` (dsd-fme itself cannot be part of this repository,
//! `docs/plugins-dsd.md`); the others are written by hand after its sources. Regenerate the
//! expected files after an intended change with `UPDATE_GOLDEN=1 cargo test -p
//! superhet-plugin-adapters --test dsd_golden` and read the diff.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use superhet_plugin_adapters::dsd::call::Tracker;
use superhet_plugin_adapters::dsd::lines::{Protocol, parse_line};
use superhet_plugin_protocol::Package;

const START_UNIX_MS: u64 = 1_700_000_000_000;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dsd/transcripts")
}

/// Play a transcript, then three seconds of silence. A capture of the real tool takes 30 ms per
/// burst (its `Sync:` line), as on the air; a written one 100 ms per line. `---` lets half a
/// second pass.
fn replay(name: &str, fixed: Option<Protocol>) -> Vec<Value> {
    replay_with_status(name, fixed).0
}

/// The events, and the status document as it was after each line that changed it.
fn replay_with_status(name: &str, fixed: Option<Protocol>) -> (Vec<Value>, Vec<Value>) {
    let mut statuses = Vec::new();
    let text = std::fs::read_to_string(dir().join(name)).expect("transcript");
    let mut tracker = Tracker::new(true, fixed);
    let mut events = Vec::new();
    let mut now = 1000u64;
    let mut push = |emits: Vec<superhet_plugin_adapters::dsd::call::Emit>| {
        for emit in emits {
            events.push(json!({"v": 1, "type": emit.kind, "data": emit.data}));
        }
    };
    let captured = text.starts_with("# Captured");
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if line.trim() == "---" {
            now += 500;
            push(tracker.tick(now));
            continue;
        }
        now += match (captured, line.contains("Sync:")) {
            (false, _) => 100,
            (true, true) => 30,
            (true, false) => 0,
        };
        push(tracker.tick(now));
        if let Some(line) = parse_line(line) {
            push(tracker.line(line, now, START_UNIX_MS + now));
            statuses.push(tracker.status(&Value::Null));
        }
    }
    push(tracker.tick(now + 3000));
    statuses.push(tracker.status(&Value::Null));
    (events, statuses)
}

fn check(name: &str, fixed: Option<Protocol>) {
    let events = replay(&format!("{name}.log"), fixed);
    let expected_path = dir().join(format!("{name}.expected.json"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let text = serde_json::to_string_pretty(&events).expect("json") + "\n";
        std::fs::write(&expected_path, text).expect("write expected");
    }
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(&expected_path).expect("expected file"))
            .expect("expected json");
    assert_eq!(Value::Array(events.clone()), expected, "{name}");

    let package = Package::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/dsd"))
        .expect("plugins/dsd loads");
    for event in events {
        package
            .validator
            .check_value(event.clone())
            .unwrap_or_else(|err| panic!("{event}: {err}"));
    }
}

#[test]
fn dmr_two_slots_with_a_group_and_a_private_call() {
    check("dmr-two-slots", Some(Protocol::Dmr));
}

#[test]
fn a_simplex_channel_as_the_real_tool_reports_it() {
    check("dmr-simplex", Some(Protocol::Dmr));
}

#[test]
fn a_repeater_with_calls_in_both_slots_as_the_real_tool_reports_it() {
    check("dmr-repeater", None);
}

#[test]
fn talker_alias_position_and_privacy_header_as_the_real_tool_reports_them() {
    check("dmr-talker", None);
}

#[test]
fn data_and_control_signalling_as_the_real_tool_reports_them() {
    check("dmr-data", Some(Protocol::Dmr));
}

#[test]
fn trunking_signalling_and_positions() {
    check("dmr-trunking", None);
}

#[test]
fn an_encrypted_dmr_call_is_flagged_with_its_algorithm() {
    // Auto-detection: the protocol comes from the sync lines.
    check("dmr-encrypted", None);
}

#[test]
fn nxdn_ends_with_a_release_and_dpmr_by_silence() {
    check("nxdn-and-dpmr", None);
}

#[test]
fn every_status_document_of_the_transcripts_satisfies_its_schema() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../plugins/dsd/schema/status.json"))
            .expect("schema json");
    let schema = superhet_plugin_protocol::ConfigValidator::new(&schema).expect("schema");
    for name in [
        "dmr-simplex",
        "dmr-repeater",
        "dmr-talker",
        "dmr-data",
        "dmr-trunking",
        "dmr-two-slots",
        "dmr-encrypted",
        "nxdn-and-dpmr",
    ] {
        for mut status in replay_with_status(&format!("{name}.log"), None).1 {
            status["tool"] = json!({});
            schema
                .check(&status)
                .unwrap_or_else(|err| panic!("{name}: {status}: {err:?}"));
        }
    }
}

#[test]
fn the_status_of_the_captures_has_slots_timeline_system_and_radios() {
    let last = |name: &str| {
        replay_with_status(name, None)
            .1
            .into_iter()
            .rev()
            .nth(1)
            .expect("status")
    };
    let talker = last("dmr-talker.log");
    assert_eq!(talker["signal"], json!({"mode": "repeater", "cc": 1}));
    assert!(
        talker["timeline"]
            .as_array()
            .is_some_and(|t| t.iter().any(|s| s["slot"] == 2 && s["encrypted"] == true))
    );
    assert!(
        talker["ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|e| e["id"] == 1_200_001
                && e["alias"] == "N0CALL Test Radio"
                && e["position"]["lat"] == 48.137))
    );
    let data = last("dmr-data.log");
    assert_eq!(data["site"]["system"], "tier3", "{}", data["site"]);
    assert_eq!(data["messages"], 2);
    assert!(data["channels"].as_array().is_some_and(|c| c.len() == 3));
    // The written transcript walks through several systems.
    let trunking = replay_with_status("dmr-trunking.log", None).1;
    assert!(
        trunking
            .iter()
            .any(|s| s["site"]["neighbours"][0]["site"] == "5.1")
    );
}

#[test]
fn a_protocol_the_instance_is_not_set_to_gives_no_events() {
    let events = replay("dmr-two-slots.log", Some(Protocol::Nxdn));
    assert!(events.is_empty(), "{events:?}");
}
