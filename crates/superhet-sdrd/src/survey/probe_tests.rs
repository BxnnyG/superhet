//! The probe chain on recorded audio: the committed SigMF recordings of the decoder plugins
//! (NFM audio of POCSAG and APRS AFSK) are FM-modulated onto IQ, offered to the feed like the
//! device would, and what the decoder receives is checked against the original audio.
//!
//! The decoders are fakes here (shell scripts that dump their input and print one line the way
//! multimon-ng / direwolf do). Real-decoder variants run when the tools are installed.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use superhet_device::{Complex32, IqBlock};
use superhet_survey::probe::{Outcome, Spec, Tool, spec_for};

use super::{Prober, locate, remove_stale_scratch};
use crate::tap::TapShared;

const RATE: u32 = 1_024_000;
const CENTER: u64 = 466_000_000;
const OFFSET_HZ: f64 = 75_000.0;
const CHANNEL_HZ: u64 = 466_075_000;
const BLOCK_MS: u64 = 20;
const AUDIO_RATE: f64 = 22_050.0;

fn recordings() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../superhet-plugin-adapters/tests/recordings")
}

/// The first `seconds` of a committed `ri16_le` recording at 22 050 Hz, full scale 1.0.
fn recording(name: &str, seconds: f64) -> Vec<f32> {
    let bytes = std::fs::read(recordings().join(format!("{name}.sigmf-data"))).expect("recording");
    let take = (seconds * AUDIO_RATE) as usize;
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .take(take)
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect()
}

/// FM-modulate `audio` (22 050 Hz, held between samples) onto a carrier `OFFSET_HZ` above the
/// tuning, 5 kHz deviation at full scale (what `Mode::nfm` demodulates to full scale).
fn modulate(audio: &[f32]) -> Vec<IqBlock> {
    let per_block = (u64::from(RATE) * BLOCK_MS / 1000) as usize;
    let total = (audio.len() as f64 / AUDIO_RATE * f64::from(RATE)) as usize;
    let mut phase = 0.0f64;
    let mut blocks = Vec::new();
    let mut n = 0usize;
    while n < total {
        let mut samples = Vec::with_capacity(per_block);
        for _ in 0..per_block {
            let a = audio
                .get((n as f64 / f64::from(RATE) * AUDIO_RATE) as usize)
                .copied()
                .unwrap_or(0.0);
            phase += std::f64::consts::TAU * (OFFSET_HZ + 5_000.0 * f64::from(a)) / f64::from(RATE);
            samples.push(Complex32::new(
                0.5 * phase.cos() as f32,
                0.5 * phase.sin() as f32,
            ));
            n += 1;
        }
        blocks.push(IqBlock {
            center_hz: CENTER,
            sample_rate: RATE,
            tuning_epoch: 1,
            samples,
        });
    }
    blocks
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "superhet-probe-test-{tag}-{}-{}",
        std::process::id(),
        Instant::now().elapsed().subsec_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    dir
}

fn install(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// Offer the blocks at the pace of the device and collect the outcome.
fn run(
    prober: &mut Prober,
    taps: &TapShared,
    blocks: &[IqBlock],
    limit: Duration,
) -> Option<Outcome> {
    let end = Instant::now() + limit;
    for block in blocks {
        taps.probe.push(block);
        if let Some(done) = prober.poll() {
            return Some(done);
        }
        std::thread::sleep(Duration::from_millis(BLOCK_MS));
    }
    while Instant::now() < end {
        if let Some(done) = prober.poll() {
            return Some(done);
        }
        if !prober.busy() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the probe did not finish");
}

fn short(spec: Spec, seconds: u32) -> Spec {
    Spec {
        timebox_s: seconds,
        ..spec
    }
}

/// Normalised correlation of `window` with `original` over all lags (both decimated by 4).
fn best_correlation(original: &[f32], window: &[f32]) -> f32 {
    let dec = |v: &[f32]| v.iter().step_by(4).copied().collect::<Vec<f32>>();
    let (orig, win) = (dec(original), dec(window));
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let wn = norm(&win);
    let mut best = -1.0f32;
    for lag in 0..orig.len().saturating_sub(win.len()) {
        let part = &orig[lag..lag + win.len()];
        let dot: f32 = part.iter().zip(&win).map(|(a, b)| a * b).sum();
        let pn = norm(part);
        if pn > 1e-3 && wn > 1e-3 {
            best = best.max(dot / (pn * wn));
        }
    }
    best
}

fn read_s16(path: &Path) -> Vec<f32> {
    std::fs::read(path)
        .expect("dump")
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect()
}

/// A fake decoder: swallows `skip` bytes, prints `line`, dumps the rest of its input.
fn fake_decoder(dir: &Path, name: &str, skip: usize, line: &str) -> PathBuf {
    let out = dir.join("dump");
    install(
        dir,
        name,
        &format!(
            "case \" $* \" in *\" -i \"*) OUT=\"{out}.inv\";; *) OUT=\"{out}.norm\";; esac\n\
             [ -f direwolf.conf ] && ! grep -q 'ADEVICE stdin null' direwolf.conf && exit 3\n\
             head -c {skip} >/dev/null\n\
             echo '{line}'\n\
             cat > \"$OUT\"",
            out = out.display(),
        ),
    )
}

fn prober_with(taps: &Arc<TapShared>, tool: Tool, path: &Path) -> Prober {
    Prober::new(Arc::clone(taps), &[(tool, path.to_owned())])
}

#[test]
fn pocsag_audio_reaches_the_decoder_intact_and_only_the_baud_rate_is_kept() {
    let dir = scratch("pocsag");
    let tool = fake_decoder(
        &dir,
        "multimon-ng",
        22_050,
        "POCSAG1200: Address: 1234567  Function: 3  Alpha:   a text that must not be kept",
    );
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::MultimonNg, &tool);
    let original = recording("pocsag-mixed", 3.0);
    let blocks = modulate(&original);

    let spec = spec_for("pocsag").expect("spec");
    assert!(prober.start(CENTER, CHANNEL_HZ, spec));
    assert!(
        !prober.start(CENTER, CHANNEL_HZ, spec),
        "one probe at a time"
    );
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(15)).expect("outcome");

    assert!(outcome.synced);
    assert_eq!(outcome.class, "pocsag");
    assert_eq!(outcome.freq_hz, CHANNEL_HZ);
    assert!(outcome.frames >= 1);
    assert!(
        outcome.detail.contains("POCSAG 1200 baud"),
        "{}",
        outcome.detail
    );
    assert!(!outcome.detail.contains("1234567") && !outcome.detail.contains("text"));
    assert!(outcome.is_sane());

    // The decoder got what the NFM discriminator produces: the recorded audio, delayed.
    let dump = read_s16(&dir.join("dump.norm"));
    assert!(dump.len() > 22_050, "{} samples", dump.len());
    let window = &dump[4_000..4_000 + 10_000];
    let corr = best_correlation(&original, window);
    assert!(corr > 0.85, "correlation {corr}");
    assert!(dir.join("dump.inv").exists(), "both polarities run");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn afsk_audio_reaches_direwolf_with_its_config_and_no_callsign_is_kept() {
    let dir = scratch("aprs");
    let tool = fake_decoder(
        &dir,
        "direwolf",
        8_000,
        "[0.3] N0CALL-9>APRS,WIDE1-1:!5230.50N/01324.30E>Superhet APRS test",
    );
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::Direwolf, &tool);
    let original = recording("aprs-afsk1200", 3.0);
    let blocks = modulate(&original);

    assert!(prober.start(CENTER, CHANNEL_HZ, spec_for("aprs").expect("spec")));
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(15)).expect("outcome");

    // The fake exits with status 3 unless the plugin's direwolf.conf is next to it.
    assert!(outcome.synced, "{outcome:?}");
    assert_eq!(outcome.class, "aprs");
    assert!(outcome.detail.contains("AX.25 Bell 202 AFSK 1200 baud"));
    assert!(!outcome.detail.contains("N0CALL") && !outcome.detail.contains("5230"));

    let dump = read_s16(&dir.join("dump.norm"));
    assert!(dump.len() > 10_000, "{} samples", dump.len());
    let corr = best_correlation(&original, &dump[3_000..3_000 + 10_000]);
    assert!(corr > 0.85, "correlation {corr}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_silent_decoder_gives_a_recorded_failure_after_the_time_box() {
    let dir = scratch("silent");
    let tool = install(&dir, "multimon-ng", "cat > /dev/null");
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::MultimonNg, &tool);
    let blocks = modulate(&recording("pocsag-mixed", 3.0));
    assert!(prober.start(
        CENTER,
        CHANNEL_HZ,
        short(spec_for("pocsag").expect("spec"), 2)
    ));
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(10)).expect("outcome");
    assert!(!outcome.synced);
    assert_eq!(outcome.frames, 0);
    assert_eq!(outcome.class, "pocsag");
    assert!(
        outcome.detail.contains("no POCSAG paging sync"),
        "{}",
        outcome.detail
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_decoder_that_stops_reading_cannot_hold_the_probe_past_its_time_box() {
    let dir = scratch("stuck");
    let pid = dir.join("pid");
    // Never reads stdin: the pipe fills and a blocking write would hang the probe forever.
    let tool = install(
        &dir,
        "multimon-ng",
        &format!("echo $$ > \"{}\"\nexec sleep 60", pid.display()),
    );
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::MultimonNg, &tool);
    let blocks = modulate(&recording("pocsag-mixed", 4.0));
    let started = Instant::now();
    assert!(prober.start(
        CENTER,
        CHANNEL_HZ,
        short(spec_for("pocsag").expect("spec"), 2)
    ));
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(10)).expect("outcome");
    assert!(!outcome.synced);
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "took {:?}",
        started.elapsed()
    );
    // The decoder is gone with the probe.
    let pid: u32 = std::fs::read_to_string(&pid)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid");
    let end = Instant::now() + Duration::from_secs(2);
    while Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "decoder {pid} is still running"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_decoder_printing_endless_lines_is_read_with_bounded_memory() {
    let dir = scratch("longline");
    // A 3 MB line without a break, then a proper line.
    let tool = install(
        &dir,
        "multimon-ng",
        "head -c 3000000 /dev/zero | tr '\\0' 'x'\necho\necho 'POCSAG512: Address: 1'\ncat > /dev/null",
    );
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::MultimonNg, &tool);
    let blocks = modulate(&recording("pocsag-mixed", 2.0));
    assert!(prober.start(
        CENTER,
        CHANNEL_HZ,
        short(spec_for("pocsag").expect("spec"), 4)
    ));
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(10)).expect("outcome");
    // The overlong line is skipped, the following one still counts.
    assert!(outcome.synced, "{outcome:?}");
    assert!(
        outcome.detail.contains("POCSAG 512 baud"),
        "{}",
        outcome.detail
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancelling_or_retuning_ends_the_probe_without_an_outcome() {
    let dir = scratch("cancel");
    let tool = install(&dir, "multimon-ng", "cat > /dev/null");
    let taps = Arc::new(TapShared::default());
    let blocks = modulate(&recording("pocsag-mixed", 1.0));
    let spec = spec_for("pocsag").expect("spec");

    // A yield: the feed stops at once, the decoder is killed in the background.
    let mut prober = prober_with(&taps, Tool::MultimonNg, &tool);
    assert!(prober.start(CENTER, CHANNEL_HZ, spec));
    for block in blocks.iter().take(10) {
        taps.probe.push(block);
        std::thread::sleep(Duration::from_millis(BLOCK_MS));
    }
    prober.cancel();
    assert!(
        taps.probe.lock().is_none(),
        "the feed no longer serves a probe"
    );
    let end = Instant::now() + Duration::from_secs(3);
    while prober.busy() && Instant::now() < end {
        assert!(prober.poll().is_none());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!prober.busy(), "the probe thread was reaped");

    // The survey retuned: blocks of another centre end the probe by themselves.
    assert!(prober.start(CENTER, CHANNEL_HZ, spec));
    for block in blocks.iter().take(5) {
        taps.probe.push(block);
        std::thread::sleep(Duration::from_millis(BLOCK_MS));
    }
    let moved = IqBlock {
        center_hz: CENTER + 1_000_000,
        ..blocks[0].clone()
    };
    taps.probe.push(&moved);
    let end = Instant::now() + Duration::from_secs(3);
    while prober.busy() && Instant::now() < end {
        let _ = prober.poll();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!prober.busy());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_decoder_means_no_probe() {
    let taps = Arc::new(TapShared::default());
    let mut prober = Prober::new(Arc::clone(&taps), &[]);
    // dsd-fme is only ever found through its opt-in variable.
    if std::env::var_os("SUPERHET_DSD_FME_PATH").is_none() {
        assert!(!prober.start(CENTER, CHANNEL_HZ, spec_for("dmr").expect("spec")));
        assert!(locate(Tool::DsdFme).is_none());
    }
    assert!(!prober.busy());
    assert!(taps.probe.lock().is_none());
}

/// The real decoders on the real recordings, when they are installed (CI image).
fn real_probe(class: &str, tool: Tool, recording_name: &str, seconds: f64) -> Option<Outcome> {
    if locate(tool).is_none() {
        eprintln!("SKIP {class}: {} is not installed", tool.program());
        return None;
    }
    let taps = Arc::new(TapShared::default());
    let mut prober = Prober::new(Arc::clone(&taps), &[]);
    let blocks = modulate(&recording(recording_name, seconds));
    assert!(prober.start(CENTER, CHANNEL_HZ, spec_for(class).expect("spec")));
    run(&mut prober, &taps, &blocks, Duration::from_secs(40))
}

#[test]
fn multimon_ng_confirms_pocsag_on_the_recording() {
    if let Some(outcome) = real_probe("pocsag", Tool::MultimonNg, "pocsag-mixed", 14.0) {
        assert!(outcome.synced, "{outcome:?}");
        assert!(outcome.detail.contains("POCSAG"), "{}", outcome.detail);
    }
}

#[test]
fn direwolf_confirms_aprs_on_the_recording() {
    if let Some(outcome) = real_probe("aprs", Tool::Direwolf, "aprs-afsk1200", 14.0) {
        assert!(outcome.synced, "{outcome:?}");
        assert!(outcome.detail.contains("AFSK 1200"), "{}", outcome.detail);
    }
}

fn burst_bits() -> Vec<u8> {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../superhet-plugin-adapters/tests/tetra/sync-burst.bits"),
    )
    .expect("fixture")
    .lines()
    .filter(|l| !l.starts_with('#'))
    .flat_map(str::bytes)
    .map(|b| b - b'0')
    .collect()
}

/// osmo-tetra's test burst as pi/4-DQPSK at 144 kHz, brought to the device rate and mixed to
/// `OFFSET_HZ`, in blocks of 20 ms.
fn tetra_blocks() -> Vec<IqBlock> {
    use superhet_dsp::resample::Resampler;
    use superhet_plugin_adapters::tetra::phy::modulate;
    let stream: Vec<u8> = burst_bits()
        .iter()
        .copied()
        .cycle()
        .take(510 * 40)
        .collect();
    let base = modulate(&stream, 0.0, 0, 0.0);
    let (re, im): (Vec<f32>, Vec<f32>) = base.iter().map(|s| (s.re, s.im)).unzip();
    let up = |x: &[f32]| {
        let mut out = Vec::new();
        Resampler::new(144_000.0, f64::from(RATE)).process(x, &mut out);
        out
    };
    let (re, im) = (up(&re), up(&im));
    let mut phase = 0.0f64;
    let per_block = (u64::from(RATE) * BLOCK_MS / 1000) as usize;
    re.chunks(per_block)
        .zip(im.chunks(per_block))
        .map(|(re, im)| IqBlock {
            center_hz: CENTER,
            sample_rate: RATE,
            tuning_epoch: 1,
            samples: re
                .iter()
                .zip(im)
                .map(|(r, i)| {
                    phase += std::f64::consts::TAU * OFFSET_HZ / f64::from(RATE);
                    let (c, s) = (phase.cos() as f32, phase.sin() as f32);
                    Complex32::new(0.5 * (r * c - i * s), 0.5 * (r * s + i * c))
                })
                .collect(),
        })
        .collect()
}

#[test]
fn a_tetra_burst_reaches_tetra_rx_as_bits_and_only_the_cell_identity_is_kept() {
    if !Path::new("/bin/bash").exists() {
        eprintln!("SKIP tetra: no bash");
        return;
    }
    let dir = scratch("tetra");
    let out = dir.join("bits");
    let tool = install(
        &dir,
        "tetra-rx",
        &format!(
            "head -c 1500 >/dev/null\n\
             printf 'TETMON_begin FUNC:NETINFO1 CCODE:0c MCC:0106 MNC:002a DLF:392012500 ULF:382012500 LA:1 CRYPT:1 RX:0 TETMON_end' > /dev/udp/127.0.0.1/$TETRA_HACK_PORT\n\
             printf 'TETMON_begin FUNC:SDSDEC CallingSSI:1 CalledSSI:2 RX:0 TETMON_end text-must-go' > /dev/udp/127.0.0.1/$TETRA_HACK_PORT\n\
             cat > {}",
            out.display()
        ),
    );
    // /dev/udp is a bash feature.
    let body = std::fs::read_to_string(&tool).expect("script");
    std::fs::write(&tool, body.replacen("#!/bin/sh", "#!/bin/bash", 1)).expect("rewrite");
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::TetraRx, &tool);
    let blocks = tetra_blocks();
    assert!(prober.start(CENTER, CHANNEL_HZ, spec_for("tetra").expect("spec")));
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(15)).expect("outcome");
    assert!(outcome.synced, "{outcome:?}");
    assert_eq!(outcome.class, "tetra");
    assert!(
        outcome.detail.contains("colour code 12, MCC 262 MNC 42"),
        "{}",
        outcome.detail
    );
    assert!(!outcome.detail.contains("must-go"));

    // The decoder was fed demodulated bits that contain the burst we sent.
    let dump = std::fs::read(&out).expect("bits");
    let burst = burst_bits();
    let needle = &burst[100..300];
    let found = dump.windows(needle.len()).any(|w| w == needle);
    assert!(
        found,
        "the burst is not in the {} bits received",
        dump.len()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrapper_script_cannot_leave_a_child_holding_the_pipes() {
    let dir = scratch("group");
    // The wrapper's child inherits stdout and would keep the reader threads waiting.
    let tool = install(&dir, "multimon-ng", "sleep 60 &\ncat > /dev/null");
    let taps = Arc::new(TapShared::default());
    let mut prober = prober_with(&taps, Tool::MultimonNg, &tool);
    let blocks = modulate(&recording("pocsag-mixed", 3.0));
    assert!(prober.start(
        CENTER,
        CHANNEL_HZ,
        short(spec_for("pocsag").expect("spec"), 2)
    ));
    let outcome = run(&mut prober, &taps, &blocks, Duration::from_secs(10)).expect("outcome");
    assert!(!outcome.synced);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_scratch_directories_are_removed_and_nothing_else() {
    let root = scratch("stale");
    let stale = root.join("superhet-probe-123-456");
    let other = root.join("superhet-probe-test-x-1-2");
    std::fs::create_dir_all(&stale).expect("dir");
    std::fs::create_dir_all(&other).expect("dir");
    remove_stale_scratch(&root, Duration::from_secs(300));
    assert!(stale.exists(), "young directories stay");
    remove_stale_scratch(&root, Duration::ZERO);
    assert!(!stale.exists() && other.exists());
    let _ = std::fs::remove_dir_all(&root);
}
