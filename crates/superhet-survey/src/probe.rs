//! Decoder sync probes: what a short run of an external decoder on one channel has to find to
//! confirm a protocol (ADR-0036).
//!
//! The device daemon runs the tools (`crates/superhet-sdrd/src/survey/probe.rs`); this module is
//! the pure part: which class a tool can confirm, how its input is shaped, and the line parsers.
//! **A probe records identity and counts only.** The parsers look at the first characters of a
//! decoder's output line (the protocol tag, the baud rate) and discard the rest, so message
//! content (pager texts, callsigns, positions, subscriber numbers) never leaves the function;
//! this is the line section 5 TDDDG draws (`docs/band-survey.md`, "Legal note").

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Most bytes of the human-readable detail a probe outcome may carry.
pub const MAX_DETAIL: usize = 200;

/// The external decoders a probe can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// multimon-ng: POCSAG and FLEX.
    MultimonNg,
    /// direwolf: AX.25 / APRS (Bell 202, 1200 baud).
    Direwolf,
    /// tetra-rx (osmo-tetra-sq5bpf): TETRA cell synchronisation.
    TetraRx,
    /// AIS-catcher.
    AisCatcher,
    /// dsd-fme (user-installed, `SUPERHET_DSD_FME_PATH`): DMR, dPMR, NXDN.
    DsdFme,
}

impl Tool {
    /// Program name looked up on `PATH`.
    #[must_use]
    pub fn program(self) -> &'static str {
        match self {
            Self::MultimonNg => "multimon-ng",
            Self::Direwolf => "direwolf",
            Self::TetraRx => "tetra-rx",
            Self::AisCatcher => "AIS-catcher",
            Self::DsdFme => "dsd-fme",
        }
    }

    /// Environment variable that names the tool's location (file or directory), if any.
    #[must_use]
    pub fn path_env(self) -> Option<&'static str> {
        match self {
            Self::TetraRx => Some("SUPERHET_TETRA_RX_PATH"),
            Self::DsdFme => Some("SUPERHET_DSD_FME_PATH"),
            _ => None,
        }
    }

    /// The tool is never shipped and runs only when its path variable is set.
    #[must_use]
    pub fn needs_opt_in(self) -> bool {
        self == Self::DsdFme
    }
}

/// The samples a tool wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// FM discriminator audio, `s16le` mono, as the first-party decoder plugins get it.
    Audio {
        /// Sample rate, Hz.
        rate: u32,
    },
    /// Channel baseband, interleaved I/Q.
    Baseband {
        /// Sample rate, Hz.
        rate: u32,
        /// `cf32` or `cu8`.
        format: BasebandFormat,
    },
}

/// Sample encoding of a baseband input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasebandFormat {
    /// 32-bit float.
    Cf32,
    /// Unsigned 8-bit.
    Cu8,
}

/// How to probe one kind of signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    /// The class a sync confirms.
    pub class: &'static str,
    /// Its label.
    pub label: &'static str,
    /// The decoder.
    pub tool: Tool,
    /// What it reads.
    pub input: Input,
    /// Channel width the decoder expects, Hz.
    pub bandwidth_hz: u32,
    /// Longest the probe runs, seconds.
    pub timebox_s: u32,
}

/// Longest time box of any probe, seconds (the config cannot raise it).
pub const MAX_TIMEBOX_S: u32 = 30;

const POCSAG: Spec = Spec {
    class: "pocsag",
    label: "POCSAG paging",
    tool: Tool::MultimonNg,
    input: Input::Audio { rate: 22_050 },
    bandwidth_hz: 12_500,
    timebox_s: 20,
};
const APRS: Spec = Spec {
    class: "aprs",
    label: "APRS (AX.25 1200 baud)",
    tool: Tool::Direwolf,
    input: Input::Audio { rate: 22_050 },
    bandwidth_hz: 12_500,
    timebox_s: 20,
};
const TETRA: Spec = Spec {
    class: "tetra",
    label: "TETRA",
    tool: Tool::TetraRx,
    input: Input::Baseband {
        rate: 144_000,
        format: BasebandFormat::Cf32,
    },
    bandwidth_hz: 25_000,
    timebox_s: 20,
};
const AIS: Spec = Spec {
    class: "ais",
    label: "AIS",
    tool: Tool::AisCatcher,
    input: Input::Baseband {
        rate: 192_000,
        format: BasebandFormat::Cu8,
    },
    bandwidth_hz: 150_000,
    timebox_s: 20,
};
const DSD: Spec = Spec {
    class: "dmr",
    label: "Digital voice (DMR / dPMR / NXDN)",
    tool: Tool::DsdFme,
    input: Input::Audio { rate: 48_000 },
    bandwidth_hz: 12_500,
    timebox_s: 20,
};

/// The probe that can confirm a signal classified as `class`, if there is one.
#[must_use]
pub fn spec_for(class: &str) -> Option<Spec> {
    match class {
        "pocsag" => Some(POCSAG),
        "aprs" => Some(APRS),
        "tetra" => Some(TETRA),
        "ais" => Some(AIS),
        "dmr" | "pmr446_digital" => Some(DSD),
        _ => None,
    }
}

/// The direwolf configuration of a probe (same as `plugins/aprs/direwolf.conf`): audio from stdin,
/// no transmit, no servers. The runner writes it into the probe's private directory.
pub const DIREWOLF_CONF: &str = "ADEVICE stdin null\nACHANNELS 1\nCHANNEL 0\nMYCALL N0CALL\nMODEM 1200\nAGWPORT 0\nKISSPORT 0\n";

/// Arguments of the decoder processes (one list per process; every process gets the same input).
#[must_use]
pub fn arg_sets(tool: Tool) -> Vec<Vec<String>> {
    let strings = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    match tool {
        // Both polarities, like the pager plugin: the wrong one never finds a sync word.
        Tool::MultimonNg => {
            let base = [
                "-q",
                "-t",
                "raw",
                "-a",
                "POCSAG512",
                "-a",
                "POCSAG1200",
                "-a",
                "POCSAG2400",
            ];
            let mut normal = strings(&base);
            normal.extend(strings(&["-a", "FLEX_NEXT", "-"]));
            let mut inverted = strings(&base);
            inverted.extend(strings(&["-i", "-"]));
            vec![normal, inverted]
        }
        // direwolf reads audio from stdin; the config (written next to the process, see
        // `DIREWOLF_CONF`) opens no network port and cannot transmit.
        Tool::Direwolf => vec![strings(&[
            "-c",
            "direwolf.conf",
            "-r",
            "22050",
            "-t",
            "0",
            "-",
        ])],
        Tool::TetraRx => vec![strings(&["-r", "/dev/stdin"])],
        Tool::AisCatcher => vec![strings(&["-r", "cu8", ".", "-s", "192000", "-o", "1"])],
        Tool::DsdFme => vec![strings(&["-i", "-", "-o", "null", "-fa"])],
    }
}

/// What one output line proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    /// Class the line belongs to (may differ from the probed one: dsd-fme tells DMR from dPMR).
    pub class: &'static str,
    /// Its label.
    pub label: &'static str,
    /// Protocol identity without any content, e.g. `POCSAG 1200 baud`.
    pub ident: String,
}

fn sight(class: &'static str, label: &'static str, ident: impl Into<String>) -> Sighting {
    Sighting {
        class,
        label,
        ident: ident.into(),
    }
}

/// Look at one line of `tool`'s output. Only the protocol tag is read.
#[must_use]
pub fn parse_line(tool: Tool, line: &str) -> Option<Sighting> {
    match tool {
        Tool::MultimonNg => parse_multimon(line),
        Tool::Direwolf => parse_direwolf(line),
        Tool::AisCatcher => parse_ais(line),
        Tool::DsdFme => parse_dsd(line),
        // tetra-rx reports through datagrams, see `tetra_ident`.
        Tool::TetraRx => None,
    }
}

fn parse_multimon(line: &str) -> Option<Sighting> {
    let line = line.trim_start();
    for baud in ["512", "1200", "2400"] {
        let tag = format!("POCSAG{baud}:");
        if line.starts_with(&tag) {
            return Some(sight(
                "pocsag",
                "POCSAG paging",
                format!("POCSAG {baud} baud"),
            ));
        }
    }
    // FLEX_NEXT|1600/2|... : the second field is baud/levels.
    let mut fields = line.strip_prefix("FLEX_NEXT|")?.split('|');
    let rate = fields.next()?;
    let baud = rate.split('/').next()?;
    (matches!(baud, "1600" | "3200" | "6400")).then(|| {
        sight(
            "pocsag",
            "POCSAG / FLEX paging",
            format!("FLEX {baud} baud"),
        )
    })
}

fn parse_direwolf(line: &str) -> Option<Sighting> {
    // `[0.3] N0CALL-9>APRS,WIDE1-1:...`: a channel tag, then source>destination before the first
    // colon. Nothing after the tag is kept; the shape check only avoids counting log noise.
    let rest = line.trim_start().strip_prefix('[')?;
    let (_, rest) = rest.split_once(']')?;
    let head = rest.trim_start().split(':').next()?;
    let (source, path) = head.split_once('>')?;
    let call = |s: &str| {
        !s.is_empty()
            && s.len() <= 9
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'*')
    };
    (call(source) && path.split(',').next().is_some_and(call)).then(|| {
        sight(
            "aprs",
            "APRS (AX.25 1200 baud)",
            "AX.25 Bell 202 AFSK 1200 baud",
        )
    })
}

fn parse_ais(line: &str) -> Option<Sighting> {
    let line = line.trim_start();
    (line.starts_with("!AIVDM") || line.starts_with("!AIVDO"))
        .then(|| sight("ais", "AIS", "AIS (NMEA sentences)"))
}

fn parse_dsd(line: &str) -> Option<Sighting> {
    let lower = line.to_ascii_lowercase();
    let at = lower.find("sync:")?;
    let tag = &lower[at + 5..];
    // Protocol names only; colour codes and slots are not needed to confirm a protocol.
    let found = [
        ("dmr", "dmr", "DMR", "DMR"),
        ("dpmr", "dpmr", "dPMR", "dPMR"),
        ("nxdn", "nxdn", "NXDN", "NXDN"),
    ]
    .into_iter()
    .find(|(needle, ..)| tag.contains(needle))?;
    Some(sight(found.1, found.2, format!("{} sync", found.3)))
}

/// The identity of a TETRA cell from the synchronisation burst.
#[must_use]
pub fn tetra_ident(colour_code: u8, mcc: u16, mnc: u16) -> Sighting {
    sight(
        "tetra",
        "TETRA",
        format!("TETRA cell, colour code {colour_code}, MCC {mcc} MNC {mnc}"),
    )
}

/// Sightings of one probe.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    seen: BTreeMap<String, (u32, &'static str, &'static str)>,
}

impl Tally {
    /// Count a sighting.
    pub fn add(&mut self, s: Sighting) {
        self.seen.entry(s.ident).or_insert((0, s.class, s.label)).0 += 1;
    }

    /// Total sightings.
    #[must_use]
    pub fn frames(&self) -> u32 {
        self.seen.values().map(|v| v.0).sum()
    }

    /// The most frequent identity: `(ident, count, class, label)`.
    #[must_use]
    pub fn best(&self) -> Option<(&str, u32, &'static str, &'static str)> {
        self.seen
            .iter()
            .max_by_key(|(_, v)| v.0)
            .map(|(k, v)| (k.as_str(), v.0, v.1, v.2))
    }
}

/// What a finished probe tells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// Frequency probed, Hz.
    pub freq_hz: u64,
    /// Class that was confirmed or, when nothing synced, the one that was probed.
    pub class: String,
    /// Its label.
    pub label: String,
    /// The decoder found its protocol.
    pub synced: bool,
    /// Decoded frames / sync events counted (no content).
    pub frames: u32,
    /// Decoder used.
    pub tool: Tool,
    /// Seconds the probe ran.
    pub duration_s: f32,
    /// Identity and counts in words; never content.
    pub detail: String,
}

impl Outcome {
    /// Build the outcome of a probe of `spec` that ran `seconds` and counted `tally`.
    #[must_use]
    pub fn from_tally(freq_hz: u64, spec: &Spec, tally: &Tally, seconds: f32) -> Self {
        let tool = spec.tool.program();
        match tally.best() {
            Some((ident, count, class, label)) => Self {
                freq_hz,
                class: class.to_owned(),
                label: label.to_owned(),
                synced: true,
                frames: tally.frames(),
                tool: spec.tool,
                duration_s: seconds,
                detail: clip(format!(
                    "{tool}: {ident}, {count} frame{} in {seconds:.0} s",
                    if count == 1 { "" } else { "s" }
                )),
            },
            None => Self {
                freq_hz,
                class: spec.class.to_owned(),
                label: spec.label.to_owned(),
                synced: false,
                frames: 0,
                tool: spec.tool,
                duration_s: seconds,
                detail: clip(format!("{tool}: no {} sync in {seconds:.0} s", spec.label)),
            },
        }
    }

    /// Range check for an outcome that arrived over the bus.
    #[must_use]
    pub fn is_sane(&self) -> bool {
        self.freq_hz > 0
            && self.freq_hz <= crate::config::MAX_HZ + 5_000_000
            && !self.class.is_empty()
            && self.class.len() <= 40
            && self.label.len() <= 80
            && self.detail.len() <= MAX_DETAIL
            && self.duration_s.is_finite()
            && (0.0..=3600.0).contains(&self.duration_s)
    }
}

fn clip(mut text: String) -> String {
    if text.len() > MAX_DETAIL {
        let mut end = MAX_DETAIL;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pager_lines_give_the_baud_rate_and_nothing_else() {
        let s = parse_line(
            Tool::MultimonNg,
            "POCSAG1200: Address: 1234567  Function: 3  Alpha:   secret text",
        )
        .expect("sighting");
        assert_eq!(s.ident, "POCSAG 1200 baud");
        assert!(!format!("{s:?}").contains("secret"));
        assert_eq!(
            parse_line(Tool::MultimonNg, "POCSAG512: Address: 2000001").map(|s| s.ident),
            Some("POCSAG 512 baud".into())
        );
        assert_eq!(
            parse_line(
                Tool::MultimonNg,
                "FLEX_NEXT|1600/2|00.000.A|0001234567|SS|5|ALN|3.0.K|text"
            )
            .map(|s| s.ident),
            Some("FLEX 1600 baud".into())
        );
        assert!(parse_line(Tool::MultimonNg, "multimon-ng 1.3.1").is_none());
        assert!(parse_line(Tool::MultimonNg, "FLEX_NEXT|9999/2|x").is_none());
    }

    #[test]
    fn aprs_frames_are_counted_without_callsign_or_position() {
        let s = parse_line(
            Tool::Direwolf,
            "[0.3] N0CALL-9>APRS,WIDE1-1,WIDE2-1:!5230.50N/01324.30E>Superhet",
        )
        .expect("sighting");
        assert_eq!(s.class, "aprs");
        assert!(!format!("{s:?}").contains("N0CALL"));
        assert!(!format!("{s:?}").contains("5230"));
        for noise in [
            "Dire Wolf version 1.7",
            "Audio input device 0 channel 0",
            "[0.3] garbage without a path",
            "[0] this is a long line> with colon: inside",
        ] {
            assert!(parse_line(Tool::Direwolf, noise).is_none(), "{noise}");
        }
    }

    #[test]
    fn ais_and_dsd_lines() {
        assert_eq!(
            parse_line(
                Tool::AisCatcher,
                "!AIVDM,1,1,,A,15M67FC000G?ufbE`FepT@3n00Sa,0*5C"
            )
            .map(|s| s.class),
            Some("ais")
        );
        assert!(parse_line(Tool::AisCatcher, "AIS-catcher v0.58").is_none());
        let dmr = parse_line(
            Tool::DsdFme,
            "Sync: +DMR  BS VOICE        | Color Code=01 | VC1",
        )
        .expect("dmr");
        assert_eq!((dmr.class, dmr.ident.as_str()), ("dmr", "DMR sync"));
        assert_eq!(
            parse_line(Tool::DsdFme, "Sync: +NXDN96 RAN=01").map(|s| s.class),
            Some("nxdn")
        );
        assert!(parse_line(Tool::DsdFme, "Slot 1 TGT=91 SRC=3101234").is_none());
    }

    #[test]
    fn an_outcome_carries_identity_and_counts() {
        let spec = spec_for("pocsag").expect("spec");
        let mut tally = Tally::default();
        for _ in 0..3 {
            tally.add(parse_multimon("POCSAG1200: Address: 1").expect("s"));
        }
        tally.add(parse_multimon("POCSAG512: Address: 2").expect("s"));
        let o = Outcome::from_tally(466_075_000, &spec, &tally, 14.2);
        assert!(o.synced);
        assert_eq!((o.frames, o.class.as_str()), (4, "pocsag"));
        assert_eq!(o.detail, "multimon-ng: POCSAG 1200 baud, 3 frames in 14 s");
        assert!(o.is_sane());

        let none = Outcome::from_tally(466_075_000, &spec, &Tally::default(), 20.0);
        assert!(!none.synced);
        assert_eq!(none.class, "pocsag");
        assert_eq!(none.frames, 0);
    }

    #[test]
    fn tetra_identity_names_the_cell() {
        let s = tetra_ident(12, 262, 42);
        assert_eq!(s.ident, "TETRA cell, colour code 12, MCC 262 MNC 42");
    }

    #[test]
    fn only_known_classes_have_a_probe_and_the_opt_in_tool_is_marked() {
        assert!(spec_for("fm_broadcast").is_none());
        assert_eq!(
            spec_for("pmr446_digital").map(|s| s.tool),
            Some(Tool::DsdFme)
        );
        assert!(Tool::DsdFme.needs_opt_in());
        assert!(!Tool::MultimonNg.needs_opt_in());
        for class in ["pocsag", "aprs", "tetra", "ais", "dmr"] {
            let spec = spec_for(class).expect("spec");
            assert!(spec.timebox_s <= MAX_TIMEBOX_S);
            assert!(!arg_sets(spec.tool).is_empty());
        }
        assert_eq!(arg_sets(Tool::MultimonNg).len(), 2);
    }

    #[test]
    fn a_long_detail_is_clipped_on_a_character_boundary() {
        let text = clip("ä".repeat(300));
        assert!(text.len() <= MAX_DETAIL);
        assert!(text.is_char_boundary(text.len()));
    }
}
