//! Dream's status file (`--status-file`, one JSON object per second) turned into the plugin's
//! model: what is on the air right now, and the events for what changed.
//!
//! The file is a snapshot, not a log, so the tracker keeps what it announced last and emits an
//! event only when something new and stable shows up: Dream first reports a service without its
//! label, a text message while it is still being assembled, and the lock flaps at the edge of
//! reception. Everything here is a plain function of snapshots and a poll counter (no clock, no
//! I/O), which is what the unit tests and the golden test rely on.

use std::borrow::Cow;
use std::fmt::Write as _;

use serde_json::{Value, json};

/// Spectrum occupancy index of Dream (`Parameters.GetSpectrumOccup()`) to kHz: 4.5, 5, 9, 10, 18,
/// 20 (ETSI ES 201 980, table 87).
const BANDWIDTH_KHZ: [f64; 6] = [4.5, 5.0, 9.0, 10.0, 18.0, 20.0];

/// Polls (about 500 ms each) a lock must hold before `drm.signal` says "locked".
const LOCK_POLLS: u32 = 2;
/// Polls without a signal before the lock is declared lost. Dream drops "signal" for a moment on
/// a deep fade and picks it up again; 4 polls ride that out.
const LOSS_POLLS: u32 = 6;
/// A DRM label has 16 characters and a text message 128 bytes; these leave room to spare.
const MAX_LABEL_CHARS: usize = 64;
const MAX_TEXT_CHARS: usize = 512;
/// A DRM multiplex carries at most four services.
const MAX_SERVICES: usize = 4;
/// Polls a service or text must be unchanged before it is announced.
const STABLE_POLLS: u32 = 2;

/// State of one stage of the receiver, as the single character Dream prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Nothing received yet (` `).
    None,
    /// Working (`O`).
    Ok,
    /// CRC error (`*`).
    Crc,
    /// Data error (`X`).
    Error,
}

impl Stage {
    fn from_value(value: Option<&Value>) -> Self {
        match value.and_then(Value::as_str).and_then(|s| s.chars().next()) {
            Some('O') => Self::Ok,
            Some('*') => Self::Crc,
            Some('X') => Self::Error,
            _ => Self::None,
        }
    }

    /// The word used in the status document.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ok => "ok",
            Self::Crc => "crc",
            Self::Error => "error",
        }
    }
}

/// The receiver stages (`io`, `time`, `frame`, `fac`, `sdc`, `msc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stages {
    pub io: Stage,
    pub time: Stage,
    pub frame: Stage,
    pub fac: Stage,
    pub sdc: Stage,
    pub msc: Stage,
}

/// Signal quality.
#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    pub snr_db: Option<f64>,
    pub mer_db: Option<f64>,
    pub wmer_db: Option<f64>,
    pub doppler_hz: Option<f64>,
    pub delay_ms: Option<f64>,
    pub dc_freq_hz: Option<f64>,
    pub sample_offset_hz: Option<f64>,
}

/// The transmission as the FAC and SDC describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mode {
    /// Robustness mode, `A` to `D`.
    pub robustness: String,
    /// Spectrum occupancy index 0 to 5 (4.5, 5, 9, 10, 18, 20 kHz).
    pub spectrum: u8,
    pub interleaver: String,
    pub sdc_mode: String,
    pub msc_mode: String,
    pub protection_a: u8,
    pub protection_b: u8,
    pub audio_services: u8,
    pub data_services: u8,
}

impl Mode {
    /// Occupied bandwidth in kHz, when the index is known.
    #[must_use]
    pub fn bandwidth_khz(&self) -> Option<f64> {
        BANDWIDTH_KHZ.get(usize::from(self.spectrum)).copied()
    }

    fn json(&self) -> Value {
        json!({
            "robustness": self.robustness,
            "bandwidth_khz": self.bandwidth_khz(),
            "interleaver": self.interleaver,
            "sdc_mode": self.sdc_mode,
            "msc_mode": self.msc_mode,
            "protection_a": self.protection_a,
            "protection_b": self.protection_b,
            "audio_services": self.audio_services,
            "data_services": self.data_services,
        })
    }

    fn summary(&self) -> String {
        let bandwidth = self
            .bandwidth_khz()
            .map_or_else(String::new, |khz| format!(", {khz} kHz"));
        format!(
            "Mode {}{bandwidth}, {} MSC, {} SDC",
            self.robustness, self.msc_mode, self.sdc_mode
        )
    }
}

/// One service of the multiplex.
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    /// 1-based position in the multiplex (the key of Dream's service selection).
    pub index: u8,
    /// Service identifier, hexadecimal (as Dream prints it).
    pub id: String,
    pub label: String,
    pub audio: bool,
    /// `AAC`, `HE-AAC`, `HE-AAC v2`, `xHE-AAC`, `Opus`, or empty (data service, not known yet).
    pub codec: String,
    pub stereo: bool,
    pub bitrate_kbps: Option<f64>,
    /// The service Dream decodes and plays.
    pub selected: bool,
}

impl Service {
    fn key(&self) -> String {
        // The bit rate is rounded: it wobbles in the second decimal while the SDC is re-read.
        format!(
            "{}|{}|{}|{}|{}|{:?}",
            self.id,
            self.label,
            self.audio,
            self.codec,
            self.stereo,
            self.bitrate_kbps.map(|b| (b * 10.0).round() as i64)
        )
    }

    fn json(&self, xhe_aac: bool) -> Value {
        json!({
            "index": self.index,
            "id": self.id,
            "label": self.label,
            "audio": self.audio,
            "codec": self.codec,
            "stereo": self.stereo,
            "bitrate_kbps": self.bitrate_kbps,
            "selected": self.selected,
            // Dream decodes xHE-AAC only when it was built with fdk-aac (docs/plugins-drm.md).
            "playable": self.audio && (self.codec != "xHE-AAC" || xhe_aac),
        })
    }

    fn summary(&self) -> String {
        let name = if self.label.is_empty() {
            format!("Service {}", self.id)
        } else {
            self.label.clone()
        };
        let what = if self.audio { "audio" } else { "data" };
        let codec = if self.codec.is_empty() {
            what.to_owned()
        } else {
            self.codec.clone()
        };
        match self.bitrate_kbps {
            Some(rate) => format!("{name}: {codec} {rate:.1} kbit/s"),
            None => format!("{name}: {codec}"),
        }
    }
}

/// One reading of the status file.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub stages: Stages,
    pub if_level_db: Option<f64>,
    /// Dream reports a decodable DRM signal (FAC read, `signal: true`).
    pub signal: bool,
    pub quality: Option<Signal>,
    pub mode: Option<Mode>,
    pub services: Vec<Service>,
    /// Text message of the selected service.
    pub text: Option<String>,
    /// Time from the multiplex (UTC, `YYYY-MM-DDTHH:MM`).
    pub time_utc: Option<String>,
}

fn number(object: &Value, key: &str) -> Option<f64> {
    object.get(key).and_then(Value::as_f64)
}

fn small(object: &Value, key: &str) -> u8 {
    object
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u8::try_from(n).ok())
        .unwrap_or(0)
}

/// The first `max` characters: what comes over the air gets no more room than this.
fn capped(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn text(object: &Value, key: &str, max: usize) -> String {
    capped(
        object.get(key).and_then(Value::as_str).unwrap_or_default(),
        max,
    )
}

impl Snapshot {
    /// Parse the status file as read from disk. Dream copies over-the-air labels and text into
    /// it unchecked, so bytes that are not UTF-8 become replacement characters.
    ///
    /// # Errors
    /// As [`Snapshot::parse`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::parse(&String::from_utf8_lossy(bytes))
    }

    /// Parse the status file.
    ///
    /// # Errors
    /// The text is not a JSON object (a half-written file cannot happen, Dream renames it into
    /// place, but a different Dream version could write something else).
    pub fn parse(text_in: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(&escape_controls(text_in))
            .map_err(|err| format!("status: {err}"))?;
        if !value.is_object() {
            return Err("status is not an object".to_owned());
        }
        let stages = Stages {
            io: Stage::from_value(value.get("io")),
            time: Stage::from_value(value.get("time")),
            frame: Stage::from_value(value.get("frame")),
            fac: Stage::from_value(value.get("fac")),
            sdc: Stage::from_value(value.get("sdc")),
            msc: Stage::from_value(value.get("msc")),
        };
        let signal = value.get("signal").and_then(Value::as_bool) == Some(true);
        let quality = signal.then(|| Signal {
            snr_db: number(&value, "snr"),
            mer_db: number(&value, "mer"),
            wmer_db: number(&value, "wmer"),
            doppler_hz: number(&value, "doppler_hz"),
            delay_ms: number(&value, "delay_ms"),
            dc_freq_hz: number(&value, "dc_freq"),
            sample_offset_hz: number(&value, "sample_offset_hz"),
        });
        let mode = (signal && value.get("robustness").is_some()).then(|| Mode {
            robustness: text(&value, "robustness", 8),
            spectrum: small(&value, "spectrum"),
            interleaver: text(&value, "interleaver", 32),
            sdc_mode: text(&value, "sdc_mode", 32),
            msc_mode: text(&value, "msc_mode", 32),
            protection_a: small(&value, "protection_a"),
            protection_b: small(&value, "protection_b"),
            audio_services: small(&value, "audio_services"),
            data_services: small(&value, "data_services"),
        });
        let services = value
            .get("services")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .take(MAX_SERVICES)
                    .map(|s| Service {
                        index: small(s, "index"),
                        id: text(s, "id", 16),
                        label: text(s, "label", MAX_LABEL_CHARS),
                        audio: s.get("audio").and_then(Value::as_bool) == Some(true),
                        codec: text(s, "codec", 32),
                        stereo: s.get("stereo").and_then(Value::as_bool) == Some(true),
                        bitrate_kbps: number(s, "bitrate"),
                        selected: s.get("selected").and_then(Value::as_bool) == Some(true),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            stages,
            if_level_db: number(&value, "if_level"),
            signal,
            quality,
            mode,
            services,
            text: value
                .get("text")
                .and_then(Value::as_str)
                .map(|t| capped(t, MAX_TEXT_CHARS))
                .filter(|t| !t.is_empty()),
            time_utc: value
                .get("time_utc")
                .and_then(Value::as_str)
                .map(|t| capped(t, 32)),
        })
    }
}

/// Escape raw control characters inside JSON strings. They come from over-the-air text and
/// would make the whole document unreadable.
fn escape_controls(json: &str) -> Cow<'_, str> {
    if !json.chars().any(|c| c < ' ') {
        return Cow::Borrowed(json);
    }
    let mut out = String::with_capacity(json.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in json.chars() {
        if in_string && c < ' ' {
            // A backslash right before it is completed to the same escape.
            if !escaped {
                out.push('\\');
            }
            let _ = write!(out, "u{:04x}", u32::from(c));
            escaped = false;
            continue;
        }
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = in_string;
        } else if c == '"' {
            in_string = !in_string;
        }
        out.push(c);
    }
    Cow::Owned(out)
}

/// An event to send to the host.
#[derive(Clone, Debug, PartialEq)]
pub struct Emit {
    pub kind: &'static str,
    pub data: Value,
}

/// Something announced after it held still for [`STABLE_POLLS`].
struct Settled<T> {
    announced: Option<T>,
    candidate: Option<T>,
    seen: u32,
}

impl<T> Default for Settled<T> {
    fn default() -> Self {
        Self {
            announced: None,
            candidate: None,
            seen: 0,
        }
    }
}

impl<T: Clone + PartialEq> Settled<T> {
    /// Feed the current reading; returns it once it is new and stable.
    fn feed(&mut self, now: Option<T>) -> Option<T> {
        let Some(now) = now else {
            self.candidate = None;
            self.seen = 0;
            return None;
        };
        if self.announced.as_ref() == Some(&now) {
            self.candidate = None;
            self.seen = 0;
            return None;
        }
        if self.candidate.as_ref() == Some(&now) {
            self.seen += 1;
        } else {
            self.candidate = Some(now);
            self.seen = 1;
        }
        if self.seen >= STABLE_POLLS {
            self.announced.clone_from(&self.candidate);
            self.candidate = None;
            self.seen = 0;
            return self.announced.clone();
        }
        None
    }
}

/// What the plugin knows about the reception.
pub struct Tracker {
    locked: bool,
    streak: u32,
    last: Option<Snapshot>,
    mode: Settled<Mode>,
    services: Vec<(u8, Settled<String>)>,
    text: Settled<String>,
    /// Number of different services announced so far (the status shows it).
    announced_services: u32,
    /// The tool can decode xHE-AAC (it printed that it loaded fdk-aac).
    pub xhe_aac: bool,
    dirty: bool,
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

impl Tracker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            locked: false,
            streak: 0,
            last: None,
            mode: Settled::default(),
            services: Vec::new(),
            text: Settled::default(),
            announced_services: 0,
            xhe_aac: false,
            dirty: true,
        }
    }

    /// Whether the lock (debounced) is held.
    #[must_use]
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// True once after the status document changed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Feed one reading of the status file, get the events it causes.
    pub fn update(&mut self, snapshot: Snapshot) -> Vec<Emit> {
        let mut emits = Vec::new();
        let raw = snapshot.signal;
        if raw == self.locked {
            self.streak = 0;
        } else {
            self.streak += 1;
            let needed = if raw { LOCK_POLLS } else { LOSS_POLLS };
            if self.streak >= needed {
                self.locked = raw;
                self.streak = 0;
                emits.push(self.signal_event(&snapshot));
            }
        }
        if self.locked {
            if let Some(mode) = self.mode.feed(snapshot.mode.clone()) {
                emits.push(Emit {
                    kind: "drm.mode",
                    data: {
                        let mut data = mode.json();
                        data["summary"] = json!(mode.summary());
                        data
                    },
                });
            }
            for service in &snapshot.services {
                let slot = match self.services.iter().position(|(i, _)| *i == service.index) {
                    Some(slot) => slot,
                    None => {
                        self.services.push((service.index, Settled::default()));
                        self.services.len() - 1
                    }
                };
                if self.services[slot].1.feed(Some(service.key())).is_some() {
                    self.announced_services += 1;
                    let mut data = service.json(self.xhe_aac);
                    data["summary"] = json!(service.summary());
                    emits.push(Emit {
                        kind: "drm.service",
                        data,
                    });
                }
            }
            let selected = snapshot.services.iter().find(|s| s.selected);
            let message = snapshot.text.clone();
            if let Some(announced) = self.text.feed(message) {
                let mut data = json!({ "text": announced });
                if let Some(service) = selected {
                    data["service"] = json!(service.id);
                    data["label"] = json!(service.label);
                }
                emits.push(Emit {
                    kind: "drm.text",
                    data,
                });
            }
        } else {
            // Out of lock: nothing is being decoded, so a text must be re-read after the next
            // lock (a different station may be tuned) but known services stay announced.
            self.text.feed(None);
        }
        if self.last.as_ref() != Some(&snapshot) || !emits.is_empty() {
            self.dirty = true;
        }
        self.last = Some(snapshot);
        emits
    }

    fn signal_event(&self, snapshot: &Snapshot) -> Emit {
        let mut data = json!({ "locked": self.locked });
        if self.locked {
            if let Some(q) = &snapshot.quality {
                data["snr_db"] = json!(q.snr_db);
                data["mer_db"] = json!(q.mer_db);
            }
            if let Some(mode) = &snapshot.mode {
                data["mode"] = json!(mode.robustness);
                data["bandwidth_khz"] = json!(mode.bandwidth_khz());
            }
            data["summary"] = json!("DRM signal locked");
        } else {
            data["summary"] = json!("DRM signal lost");
        }
        Emit {
            kind: "drm.signal",
            data,
        }
    }

    /// The status document of the instance. `tool` is the `tool` member (state, path, codecs).
    #[must_use]
    pub fn status(&self, tool: &Value) -> Value {
        let mut doc = json!({
            "tool": tool,
            "locked": self.locked,
            "signal": null,
            "stages": null,
            "mode": null,
            "services": [],
            "text": null,
            "time_utc": null,
            "if_level_db": null,
        });
        if let Some(last) = &self.last {
            doc["stages"] = json!({
                "io": last.stages.io.word(),
                "time": last.stages.time.word(),
                "frame": last.stages.frame.word(),
                "fac": last.stages.fac.word(),
                "sdc": last.stages.sdc.word(),
                "msc": last.stages.msc.word(),
            });
            doc["if_level_db"] = json!(last.if_level_db);
            if self.locked {
                if let Some(q) = &last.quality {
                    doc["signal"] = json!({
                        "snr_db": q.snr_db,
                        "mer_db": q.mer_db,
                        "wmer_db": q.wmer_db,
                        "doppler_hz": q.doppler_hz,
                        "delay_ms": q.delay_ms,
                        "dc_freq_hz": q.dc_freq_hz,
                        "sample_offset_hz": q.sample_offset_hz,
                    });
                }
                doc["mode"] = last.mode.as_ref().map_or(Value::Null, Mode::json);
                doc["services"] =
                    Value::Array(last.services.iter().map(|s| s.json(self.xhe_aac)).collect());
                doc["text"] = json!(last.text);
                doc["time_utc"] = json!(last.time_utc);
            }
        }
        doc["announced_services"] = json!(self.announced_services);
        doc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garbled_over_the_air_bytes_do_not_break_the_status() {
        let bytes = b"{\"signal\":true,\"text\":\"a\xffb\x01c\nd\\\te\",\"services\":[{\"index\":1,\"label\":\"X\xc3\"}]}\n";
        let snapshot = Snapshot::from_bytes(bytes).expect("readable");
        assert_eq!(snapshot.text.as_deref(), Some("a\u{fffd}b\u{1}c\nd\te"));
        assert_eq!(snapshot.services[0].label, "X\u{fffd}");
    }

    #[test]
    fn over_the_air_strings_and_the_service_list_are_capped() {
        let long = "ä".repeat(2000);
        let service = json!({ "index": 1, "id": long, "label": long, "codec": long });
        let document = json!({ "text": long, "services": vec![service; 9] });
        let snapshot = Snapshot::parse(&document.to_string()).expect("readable");
        assert_eq!(
            snapshot.text.map(|t| t.chars().count()),
            Some(MAX_TEXT_CHARS)
        );
        assert_eq!(snapshot.services.len(), MAX_SERVICES);
        assert_eq!(snapshot.services[0].label.chars().count(), MAX_LABEL_CHARS);
        assert_eq!(snapshot.services[0].id.chars().count(), 16);
    }

    const LOCKED: &str = r#"{"io":"O","time":"O","frame":"O","fac":"O","sdc":"O","msc":"O","if_level":-10.3,"signal":true,"snr":35.0,"wmer":57.0,"mer":57.0,"dc_freq":6000.00,"sample_offset_hz":0.00,"doppler_hz":0.38,"delay_ms":2.15,"robustness":"B","spectrum":3,"interleaver":"long","sdc_mode":"16-QAM","msc_mode":"64-QAM","protection_a":0,"protection_b":1,"audio_services":1,"data_services":0,"services":[{"index":1,"id":"4D2","label":"Superhet Test","audio":true,"codec":"AAC","stereo":false,"bitrate":20.96,"selected":true}]}"#;
    const NO_SIGNAL: &str = r#"{"io":"O","time":" ","frame":" ","fac":" ","sdc":" ","msc":" ","if_level":null,"signal":false,"services":[]}"#;

    fn locked() -> Snapshot {
        Snapshot::parse(LOCKED).expect("locked snapshot")
    }

    fn quiet() -> Snapshot {
        Snapshot::parse(NO_SIGNAL).expect("quiet snapshot")
    }

    fn kinds(emits: &[Emit]) -> Vec<&'static str> {
        emits.iter().map(|e| e.kind).collect()
    }

    #[test]
    fn a_locked_status_file_is_read_completely() {
        let s = locked();
        assert!(s.signal);
        assert_eq!(s.stages.msc, Stage::Ok);
        assert_eq!(s.if_level_db, Some(-10.3));
        let q = s.quality.expect("quality");
        assert_eq!((q.snr_db, q.mer_db), (Some(35.0), Some(57.0)));
        let mode = s.mode.expect("mode");
        assert_eq!(mode.robustness, "B");
        assert_eq!(mode.bandwidth_khz(), Some(10.0));
        assert_eq!((mode.protection_a, mode.protection_b), (0, 1));
        assert_eq!(s.services.len(), 1);
        assert_eq!(s.services[0].label, "Superhet Test");
        assert_eq!(s.services[0].bitrate_kbps, Some(20.96));
        assert_eq!(s.text, None);
    }

    #[test]
    fn without_signal_there_is_no_quality_and_no_mode() {
        let s = quiet();
        assert!(!s.signal && s.quality.is_none() && s.mode.is_none());
        assert_eq!(s.stages.time, Stage::None);
        assert_eq!(s.if_level_db, None);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(Snapshot::parse("").is_err());
        assert!(Snapshot::parse("[1]").is_err());
        assert!(Snapshot::parse("{").is_err());
    }

    #[test]
    fn every_spectrum_index_maps_to_its_bandwidth() {
        let widths: Vec<f64> = (0..6u8)
            .map(|spectrum| {
                Mode {
                    robustness: "A".into(),
                    spectrum,
                    interleaver: String::new(),
                    sdc_mode: String::new(),
                    msc_mode: String::new(),
                    protection_a: 0,
                    protection_b: 0,
                    audio_services: 0,
                    data_services: 0,
                }
                .bandwidth_khz()
                .expect("known")
            })
            .collect();
        assert_eq!(widths, [4.5, 5.0, 9.0, 10.0, 18.0, 20.0]);
    }

    #[test]
    fn lock_service_and_mode_are_announced_once_the_lock_holds() {
        let mut tracker = Tracker::new();
        // One good reading is not a lock yet.
        assert!(tracker.update(locked()).is_empty());
        let first = tracker.update(locked());
        assert_eq!(kinds(&first), ["drm.signal"]);
        assert_eq!(first[0].data["locked"], true);
        assert_eq!(first[0].data["mode"], "B");
        assert_eq!(first[0].data["bandwidth_khz"], 10.0);
        // Mode and service are announced once they held still for a second reading.
        let later = tracker.update(locked());
        assert_eq!(kinds(&later), ["drm.mode", "drm.service"]);
        assert_eq!(later[0].data["msc_mode"], "64-QAM");
        assert_eq!(later[0].data["bandwidth_khz"], 10.0);
        assert_eq!(later[1].data["label"], "Superhet Test");
        assert_eq!(later[1].data["codec"], "AAC");
        assert_eq!(later[1].data["playable"], true);
        assert_eq!(later[1].data["summary"], "Superhet Test: AAC 21.0 kbit/s");
        for _ in 0..10 {
            assert!(tracker.update(locked()).is_empty());
        }
    }

    #[test]
    fn a_label_that_arrives_late_does_not_announce_the_empty_service() {
        let mut tracker = Tracker::new();
        let mut unlabelled = locked();
        unlabelled.services[0].label = String::new();
        let mut kinds_seen = Vec::new();
        for _ in 0..2 {
            kinds_seen.extend(kinds(&tracker.update(unlabelled.clone())));
        }
        // The lock and the mode are out; the service waits for two identical readings.
        let after = tracker.update(unlabelled.clone());
        kinds_seen.extend(kinds(&after));
        assert!(kinds_seen.contains(&"drm.service"), "{kinds_seen:?}");
        // Now the label appears: the service is announced again, once the label held still.
        assert!(tracker.update(locked()).is_empty());
        let relabelled = tracker.update(locked());
        assert_eq!(kinds(&relabelled), ["drm.service"]);
        assert_eq!(relabelled[0].data["label"], "Superhet Test");
    }

    #[test]
    fn a_short_fade_keeps_the_lock_and_a_long_one_loses_it() {
        let mut tracker = Tracker::new();
        for _ in 0..4 {
            tracker.update(locked());
        }
        assert!(tracker.locked());
        for _ in 0..(LOSS_POLLS - 1) {
            assert!(tracker.update(quiet()).is_empty());
            assert!(tracker.locked());
        }
        // The signal is back before the limit: no event, no re-announcement.
        assert!(tracker.update(locked()).is_empty());
        for _ in 0..(LOSS_POLLS - 1) {
            tracker.update(quiet());
        }
        let lost = tracker.update(quiet());
        assert_eq!(kinds(&lost), ["drm.signal"]);
        assert_eq!(lost[0].data["locked"], false);
        assert!(!tracker.locked());
        // Back again: the lock is announced, the same station is not announced a second time.
        let mut again = Vec::new();
        for _ in 0..4 {
            again.extend(kinds(&tracker.update(locked())));
        }
        assert_eq!(again, ["drm.signal"]);
    }

    #[test]
    fn text_messages_are_announced_when_they_change_and_settle() {
        let mut tracker = Tracker::new();
        for _ in 0..4 {
            tracker.update(locked());
        }
        let with = |text: &str| {
            let mut s = locked();
            s.text = Some(text.to_owned());
            s
        };
        assert!(tracker.update(with("Now playing: A")).is_empty());
        let first = tracker.update(with("Now playing: A"));
        assert_eq!(kinds(&first), ["drm.text"]);
        assert_eq!(first[0].data["text"], "Now playing: A");
        assert_eq!(first[0].data["service"], "4D2");
        assert_eq!(first[0].data["label"], "Superhet Test");
        // A half-assembled text that changes every reading is not announced.
        assert!(tracker.update(with("Now playing: B")).is_empty());
        assert!(tracker.update(with("Now playing: BC")).is_empty());
        assert!(tracker.update(with("Now playing: BCD")).is_empty());
        let settled = tracker.update(with("Now playing: BCD"));
        assert_eq!(settled[0].data["text"], "Now playing: BCD");
    }

    #[test]
    fn xhe_aac_is_flagged_unplayable_without_the_codec() {
        let mut tracker = Tracker::new();
        let mut xhe = locked();
        xhe.services[0].codec = "xHE-AAC".into();
        let mut services = Vec::new();
        for _ in 0..4 {
            services.extend(tracker.update(xhe.clone()));
        }
        let service = services
            .iter()
            .find(|e| e.kind == "drm.service")
            .expect("service");
        assert_eq!(service.data["codec"], "xHE-AAC");
        assert_eq!(service.data["playable"], false);
        let doc = tracker.status(&json!({"state": "ready"}));
        assert_eq!(doc["services"][0]["playable"], false);
        tracker.xhe_aac = true;
        let doc = tracker.status(&json!({"state": "ready"}));
        assert_eq!(doc["services"][0]["playable"], true);
    }

    #[test]
    fn the_status_document_follows_the_lock() {
        let mut tracker = Tracker::new();
        let tool = json!({"state": "ready"});
        let idle = tracker.status(&tool);
        assert_eq!(idle["locked"], false);
        assert_eq!(idle["services"], json!([]));
        for _ in 0..4 {
            tracker.update(locked());
        }
        let doc = tracker.status(&tool);
        assert_eq!(doc["locked"], true);
        assert_eq!(doc["signal"]["snr_db"], 35.0);
        assert_eq!(doc["mode"]["bandwidth_khz"], 10.0);
        assert_eq!(doc["stages"]["msc"], "ok");
        assert_eq!(doc["services"][0]["label"], "Superhet Test");
        assert_eq!(doc["tool"]["state"], "ready");
        // Out of lock the signal numbers are gone, the stages stay.
        for _ in 0..LOSS_POLLS {
            tracker.update(quiet());
        }
        let doc = tracker.status(&tool);
        assert_eq!(doc["locked"], false);
        assert_eq!(doc["signal"], Value::Null);
        assert_eq!(doc["services"], json!([]));
        assert_eq!(doc["stages"]["time"], "none");
    }

    #[test]
    fn dirty_is_set_by_changes_only() {
        let mut tracker = Tracker::new();
        assert!(tracker.take_dirty());
        assert!(!tracker.take_dirty());
        tracker.update(quiet());
        assert!(tracker.take_dirty());
        tracker.update(quiet());
        assert!(!tracker.take_dirty());
    }
}
