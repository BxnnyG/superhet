use super::*;
use serde_json::json;

#[test]
fn config_defaults_and_pipelines() {
    assert_eq!(Config::from_json(&Value::Null), Ok(Config::default()));
    assert_eq!(
        Config::from_json(&json!({})).map(|c| c.pipeline),
        Ok(Pipeline::Lrpt72)
    );
    let c = Config::from_json(&json!({"symbol_rate": "80k", "satellite": " METEOR-M2 4 ",
        "threshold_db": 4.5, "min_seconds": 90, "max_minutes": 15, "arm_seconds": 3, "hang_seconds": 20}))
    .expect("config");
    assert_eq!(c.pipeline, Pipeline::Lrpt80);
    assert_eq!(c.satellite.as_deref(), Some("METEOR-M2 4"));
    assert!((c.threshold_db - 4.5).abs() < f64::EPSILON);
    assert_eq!(c.params().arm_blocks, 12);
    assert_eq!(c.params().hang_blocks, 80);
    // APT wins over a symbol rate (which only LRPT has).
    let apt = Config::from_json(&json!({"pipeline": "apt", "symbol_rate": "80k"})).expect("apt");
    assert_eq!(apt.pipeline, Pipeline::Apt);
    assert_eq!(apt.pipeline.satdump_name(), "noaa_apt");
    assert_eq!(apt.pipeline.kind(), "apt");
}

#[test]
fn config_rejects_bad_values_naming_the_key() {
    for (bad, key) in [
        (json!({"pipeline": "hrpt"}), "pipeline"),
        (json!({"symbol_rate": "72"}), "symbol_rate"),
        (json!({"satellite": ""}), "satellite"),
        (json!({"threshold_db": 0.1}), "threshold_db"),
        (json!({"min_seconds": 1}), "min_seconds"),
        (json!({"max_minutes": 100}), "max_minutes"),
        (json!({"arm_seconds": "x"}), "arm_seconds"),
        (json!({"hang_seconds": 0}), "hang_seconds"),
        (json!({"bogus": 1}), "bogus"),
        (json!(5), "object"),
    ] {
        let err = Config::from_json(&bad).expect_err("must fail");
        assert!(err.contains(key), "{err}");
    }
}

#[test]
fn satdump_command_line() {
    let args = satdump_args(
        Pipeline::Lrpt72,
        Path::new("/w/in.cs16"),
        Path::new("/w/out"),
        192_000,
        "cs16",
    );
    assert_eq!(
        args,
        [
            "meteor_m2-x_lrpt",
            "baseband",
            "/w/in.cs16",
            "/w/out",
            "--samplerate",
            "192000",
            "--baseband_format",
            "cs16"
        ]
    );
}

#[test]
fn the_tool_is_found_by_path_directory_or_name() {
    assert_eq!(locate(None), PathBuf::from("satdump"));
    assert_eq!(locate(Some("  ")), PathBuf::from("satdump"));
    assert_eq!(
        locate(Some("/opt/x/satdump")),
        PathBuf::from("/opt/x/satdump")
    );
    let dir = std::env::temp_dir();
    assert_eq!(locate(dir.to_str()), dir.join("satdump"));
}

#[test]
fn segment_sidecars_round_trip() {
    let meta = SegmentMeta {
        instance: "i-1".into(),
        device: Some("dev0".into()),
        started_ms: 1_795_436_348_000,
        ended_ms: None,
        peak_db: Some(6.5),
        frequency_hz: Some(137_900_000),
        pipeline: Pipeline::Lrpt80,
        satellite: None,
        sample_rate: 192_000,
        format: "cs16".into(),
    };
    assert_eq!(SegmentMeta::from_json(&meta.to_json()), Some(meta));
    assert_eq!(SegmentMeta::from_json(&json!({"pipeline": "other"})), None);
}

#[test]
fn pass_ids_are_directory_safe() {
    let id = pass_id(1_795_436_348_123);
    let (secs, hex) = id.split_once('-').expect("dash");
    assert_eq!(secs, "1795436348");
    assert_eq!(hex.len(), 4);
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("superhet-weather-ut-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn test_env(store: &Path, satdump: &Path) -> Env {
    Env {
        store: store.to_path_buf(),
        satdump: satdump.to_path_buf(),
        instance: "i-ut".into(),
        device: None,
        freq_hz: None,
        reserve_bytes: DEFAULT_RESERVE_BYTES,
        mem_limit_mb: DEFAULT_MEM_LIMIT_MB,
    }
}

fn test_meta(started_ms: i64, ended_ms: Option<i64>) -> SegmentMeta {
    SegmentMeta {
        instance: "i-ut".into(),
        device: None,
        started_ms,
        ended_ms,
        peak_db: None,
        frequency_hz: None,
        pipeline: Pipeline::Lrpt72,
        satellite: None,
        sample_rate: SAMPLE_RATE,
        format: "cs16".into(),
    }
}

#[test]
fn one_pass_never_exceeds_the_byte_cap() {
    let bytes = |minutes| max_blocks_for(minutes) as u64 * BLOCK_BYTES as u64;
    assert!(bytes(40) <= MAX_IQ_BYTES, "40 min is {} bytes", bytes(40));
    assert!(
        bytes(40) > MAX_IQ_BYTES / 2,
        "the cap is not far below the limit"
    );
    // A short setting is not stretched.
    assert_eq!(max_blocks_for(5), 1200);
}

#[test]
fn satdump_runs_with_a_memory_ceiling_and_few_threads() {
    let dir = scratch("limits");
    let report = dir.join("report");
    let stub = dir.join("stub");
    fs::write(
        &stub,
        format!(
            "#!/bin/sh\n{{ ulimit -v; echo \"$OMP_NUM_THREADS\"; }} > \"{}\"\nexit 3\n",
            report.display()
        ),
    )
    .expect("stub");
    fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
    let store = dir.join("store");
    fs::create_dir_all(store.join(".work")).expect("work");
    let mut env = test_env(&store, &stub);
    env.mem_limit_mb = 700;
    let iq = store.join(".work").join("i-ut-1.cs16");
    fs::write(&iq, [0u8; 8]).expect("iq");
    let outcome = decode_file(&env, &iq, &test_meta(1, Some(2)));
    assert!(matches!(outcome, Decoded::Failed(_)), "{outcome:?}");
    let text = fs::read_to_string(&report).expect("report");
    assert_eq!(text.lines().collect::<Vec<_>>(), ["716800", "2"]);
    assert!(!iq.exists(), "the recording is removed after the decode");
    // A tool that is not there is still told apart from one that failed.
    env.satdump = dir.join("nope");
    fs::write(&iq, [0u8; 8]).expect("iq");
    let outcome = decode_file(&env, &iq, &test_meta(1, Some(2)));
    assert!(matches!(outcome, Decoded::ToolMissing), "{outcome:?}");
    assert!(!iq.exists(), "no recording is kept for a missing tool");
    let _ = fs::remove_dir_all(&dir);
}

/// `quiet` seconds of faint noise, then `seconds` of loud pseudo-random cs16.
fn signal(quiet: usize, seconds: usize) -> Vec<u8> {
    let frames = SAMPLE_RATE as usize;
    let mut seed = 7u32;
    let mut out = Vec::new();
    for (count, amplitude) in [(quiet, 300i32), (seconds, 6000)] {
        for _ in 0..count * frames * 2 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = ((seed >> 8) as i32 % (2 * amplitude + 1)) - amplitude;
            out.extend_from_slice(&(v as i16).to_le_bytes());
        }
    }
    out
}

#[test]
fn a_pass_is_not_recorded_when_the_disk_cannot_hold_it() {
    let dir = scratch("disk");
    let store = dir.join("store");
    let mut env = test_env(&store, &dir.join("nope"));
    // More than any disk has free.
    env.reserve_bytes = u64::MAX / 2;
    if free_bytes(&dir).is_none() {
        return; // no `df` here; nothing is refused then
    }
    let cfg = Config {
        arm_seconds: 2,
        hang_seconds: 2,
        min_seconds: 3,
        threshold_db: 6.0,
        ..Config::default()
    };
    let data = signal(4, 8);
    assert_eq!(
        run_stream(&cfg, &env, std::io::Cursor::new(data)),
        ExitCode::SUCCESS
    );
    let left: Vec<_> = fs::read_dir(store.join(".work"))
        .expect("work")
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    let _ = fs::remove_dir_all(&dir);
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn start_up_removes_leftovers_and_keeps_only_decodable_passes() {
    let dir = scratch("sweep");
    let store = dir.join("store");
    let work = store.join(".work");
    fs::create_dir_all(&work).expect("work");
    let env = test_env(&store, &dir.join("nope"));
    let cfg = Config::default();
    let long = vec![0u8; 1024];
    let write_segment = |stem: &str, started: i64, ended: Option<i64>, iq: &[u8]| {
        fs::write(work.join(format!("{stem}.cs16")), iq).expect("iq");
        fs::write(
            work.join(format!("{stem}.json")),
            test_meta(started, ended).to_json().to_string(),
        )
        .expect("sidecar");
    };
    // An interrupted pass of ours that is long enough, one that is too short, and a crashed
    // decode (output directory, log, staging directory) of ours.
    write_segment("i-ut-1000", 1000, Some(1_000_000), &long);
    write_segment("i-ut-2000", 2000, Some(3000), &[0u8; 64]);
    fs::create_dir_all(work.join("i-ut-1000-out").join("x")).expect("out");
    fs::write(work.join("i-ut-1000.log"), "log").expect("log");
    fs::write(work.join("i-ut-3000.cs16"), [0u8; 16]).expect("orphan iq");
    fs::create_dir_all(work.join(format!("{}.stage", pass_id(2000)))).expect("stage");
    // A neighbour's fresh files stay, an old one goes.
    fs::write(work.join("other-5.cs16"), [0u8; 16]).expect("other");
    fs::write(work.join("other-6.cs16"), [0u8; 16]).expect("old other");
    let old = SystemTime::now() - Duration::from_secs(3 * 3600);
    fs::File::options()
        .write(true)
        .open(work.join("other-6.cs16"))
        .expect("open")
        .set_modified(old)
        .expect("mtime");

    let keep = sweep(&env, &cfg);
    assert_eq!(keep.len(), 1);
    assert_eq!(keep[0].2.started_ms, 1000);
    assert_eq!(
        names_in(&work),
        ["i-ut-1000.cs16", "i-ut-1000.json", "other-5.cs16"]
    );

    // Decoding it (the tool is missing here) leaves nothing of it behind either.
    recover(&env, keep);
    assert_eq!(names_in(&work), ["other-5.cs16"]);
    let _ = fs::remove_dir_all(&dir);
}
