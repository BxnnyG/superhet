//! Parser for `welle-cli`'s `GET /mux.json` (welle.io 2.4, `src/welle-cli/jsonconvert.cpp`).
//!
//! Only what the plugin needs is read, and every field is optional: the document changes
//! between welle.io releases and while the receiver is still locking on, so a missing or
//! oddly typed field never fails the parse.

use serde_json::Value;

/// Audio coding of a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// MPEG-1/2 Layer II (classic DAB).
    Dab,
    /// HE-AAC v2 in DAB+ superframes.
    DabPlus,
    /// No audio component (data service).
    Data,
}

impl Codec {
    /// Name for events and the UI.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Dab => "DAB",
            Self::DabPlus => "DAB+",
            Self::Data => "data",
        }
    }
}

/// The ensemble as far as it is decoded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ensemble {
    /// Ensemble label (16 characters, trailing blanks trimmed).
    pub label: String,
    /// Ensemble id as four upper-case hex digits (`D218`).
    pub eid: String,
    /// Extended country code as two hex digits.
    pub ecc: String,
    /// Short label of the ensemble, empty if none.
    pub short_label: String,
}

impl Ensemble {
    /// Whether the receiver has decoded an ensemble id at all.
    #[must_use]
    pub fn known(&self) -> bool {
        !self.eid.trim_start_matches('0').is_empty()
    }
}

/// One component of a service: the audio itself, or data riding along.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Component {
    /// Component number as welle counts it.
    pub nr: u64,
    pub primary: bool,
    /// Scrambled (conditional access).
    pub ca: bool,
    /// `audio`, `streamdata`, `packetdata` or `fidc`.
    pub transport: String,
    /// Audio or data service component type as welle names it, empty if unknown.
    pub kind: String,
    /// Component label, usually empty.
    pub label: String,
    /// Service component id of packet data.
    pub scid: Option<u64>,
    pub subchannel: Option<u64>,
    /// kbit/s.
    pub bitrate: Option<u64>,
    /// Capacity units the sub-channel occupies (of 864), and where they start.
    pub cu: Option<u64>,
    pub start_cu: Option<u64>,
    pub protection: String,
}

/// Transmitter identification: one main / sub id pair heard on the channel.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tii {
    /// Main id (welle: `pattern`) and sub id (welle: `comb`).
    pub main: u64,
    pub sub: u64,
    /// Arrival delay relative to the receiver's symbol timing, in samples and kilometres.
    pub delay: Option<i64>,
    pub delay_km: Option<f64>,
}

/// Date and time of the ensemble.
#[derive(Debug, Clone, PartialEq)]
pub struct EnsembleTime {
    /// `YYYY-MM-DDTHH:MM`, UTC.
    pub utc: String,
    /// Local time offset in hours. welle computes it as hours + minutes / 30, so a half-hour
    /// zone arrives one half hour too high (+5:30 as 6).
    pub offset_h: f64,
}

/// One service (station).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// Service id, numeric.
    pub sid: u32,
    /// Service id as welle prints it (four upper-case hex digits, eight for data).
    pub sid_hex: String,
    /// Service label, trimmed; empty until the label was received.
    pub label: String,
    /// Programme type name (`News`, `Pop Music`, ...), empty if unknown.
    pub pty: String,
    /// Language name, empty if unknown.
    pub language: String,
    /// Audio coding.
    pub codec: Codec,
    /// Bit rate of the primary audio component (kbit/s).
    pub bitrate: Option<u32>,
    /// Protection profile as welle names it.
    pub protection: String,
    /// Dynamic label text, only while the receiver decodes this service.
    pub dls: Option<String>,
    /// Change counter of the MOT slideshow (Unix seconds in welle), 0 if none was received.
    pub mot_changed: i64,
    /// Reed-Solomon / AAC / frame errors counted while decoding (all three added up).
    pub audio_errors: u64,
    /// Whether welle offers an MP3 stream for the service.
    pub has_stream: bool,
    pub short_label: String,
    /// The audio format welle decodes, only while the service is decoded.
    pub audio_mode: String,
    /// Hz, only while the service is decoded.
    pub sample_rate: Option<u64>,
    /// Peak sample values of the decoded audio (0..=32767), left and right.
    pub level: Option<(u64, u64)>,
    /// Unix seconds of that measurement, 0 if welle does not say.
    pub level_time: i64,
    /// Frame, Reed-Solomon and AAC errors (their sum is `audio_errors`).
    pub errors: (u64, u64, u64),
    /// The X-PAD length announced by the station does not match the one received.
    pub xpad_error: bool,
    /// Unix seconds of the last mismatch (welle never resets the flag), 0 if unknown.
    pub xpad_error_time: i64,
    /// Unix seconds when the dynamic label was last received, 0 if never.
    pub dls_time: i64,
    /// A component is scrambled.
    pub ca: bool,
    pub components: Vec<Component>,
}

/// What `mux.json` says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mux {
    /// The ensemble.
    pub ensemble: Ensemble,
    /// Services in the order welle lists them.
    pub services: Vec<Service>,
    /// Demodulator signal-to-noise ratio (dB); 0 until sync.
    pub snr: f64,
    /// FIC CRC errors since the channel was tuned.
    pub fic_crc_errors: u64,
    /// Frequency correction the demodulator applies (Hz).
    pub freq_correction_hz: f64,
    /// Ensemble time, once received.
    pub time: Option<EnsembleTime>,
    /// Transmitters identified on the channel.
    pub tii: Vec<Tii>,
}

fn text(value: &Value) -> String {
    // Labels are objects (`{"label": "...", "shortlabel": ...}`) in welle.io 2.x, plain
    // strings elsewhere.
    let raw = value
        .as_str()
        .or_else(|| value.get("label").and_then(Value::as_str))
        .unwrap_or_default();
    raw.trim().to_owned()
}

fn hex_upper(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.trim().trim_start_matches("0x").to_ascii_uppercase())
        .unwrap_or_default()
}

/// More than a multiplex can carry; what comes over the air gets no more room than this.
const MAX_COMPONENTS: usize = 16;
const MAX_TII: usize = 32;

fn plain(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_owned()
}

fn short_label(value: &Value) -> String {
    plain(&value["shortlabel"])
}

fn component(value: &Value) -> Component {
    let sub = &value["subchannel"];
    let kind = value["ascty"]
        .as_str()
        .or_else(|| value["dscty"].as_str())
        .unwrap_or_default();
    Component {
        nr: value["componentnr"].as_u64().unwrap_or(0),
        primary: value["primary"] == true,
        ca: value["caflag"] == true,
        transport: plain(&value["transportmode"]),
        kind: kind.to_owned(),
        label: text(&value["label"]),
        scid: value["scid"].as_u64(),
        subchannel: sub["subchid"].as_u64(),
        bitrate: sub["bitrate"].as_u64().filter(|&b| b > 0),
        cu: sub["cu"].as_u64(),
        start_cu: sub["sad"].as_u64(),
        protection: plain(&sub["protection"]),
    }
}

fn ensemble_time(value: &Value) -> Option<EnsembleTime> {
    let part = |key: &str| value[key].as_u64();
    let (year, month, day) = (part("year")?, part("month")?, part("day")?);
    let (hour, minute) = (part("hour")?, part("minutes")?);
    if !(2000..10_000).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
    {
        return None;
    }
    Some(EnsembleTime {
        utc: format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}"),
        offset_h: value["lto"].as_f64().unwrap_or(0.0),
    })
}

fn tii(value: &Value) -> Option<Tii> {
    Some(Tii {
        main: value["pattern"].as_u64()?,
        sub: value["comb"].as_u64()?,
        delay: value["delay"].as_i64(),
        delay_km: value["delay_km"].as_f64(),
    })
}

fn service(value: &Value) -> Option<Service> {
    let sid_hex = hex_upper(&value["sid"]);
    let sid = u32::from_str_radix(&sid_hex, 16).ok()?;
    let mut codec = Codec::Data;
    let mut bitrate = None;
    let mut protection = String::new();
    for component in value["components"].as_array().into_iter().flatten() {
        if component["transportmode"] != "audio" {
            continue;
        }
        let this = match component["ascty"].as_str() {
            Some("DAB+") => Codec::DabPlus,
            Some("DAB") => Codec::Dab,
            _ => continue,
        };
        // The primary component decides; keep the first audio component otherwise.
        if codec == Codec::Data || component["primary"] == true {
            codec = this;
            bitrate = component["subchannel"]["bitrate"]
                .as_u64()
                .and_then(|b| u32::try_from(b).ok());
            protection = component["subchannel"]["protection"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
        }
    }
    let dls = value["dls"]["label"]
        .as_str()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let errors = &value["errorcounters"];
    let count = |key: &str| errors[key].as_u64().unwrap_or(0);
    let components: Vec<Component> = value["components"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_COMPONENTS)
        .map(component)
        .collect();
    let audio_mode = plain(&value["mode"]);
    let level = &value["audiolevel"];
    Some(Service {
        short_label: short_label(&value["label"]),
        audio_mode: if audio_mode == "invalid" {
            String::new()
        } else {
            audio_mode
        },
        sample_rate: value["samplerate"].as_u64().filter(|&r| r > 0),
        level: level["left"].as_u64().zip(level["right"].as_u64()),
        level_time: level["time"].as_i64().unwrap_or(0),
        errors: (count("frameerrors"), count("rserrors"), count("aacerrors")),
        xpad_error: value["xpaderror"]["haserror"] == true,
        xpad_error_time: value["xpaderror"]["time"].as_i64().unwrap_or(0),
        dls_time: value["dls"]["time"].as_i64().unwrap_or(0),
        ca: components.iter().any(|c| c.ca),
        components,
        sid,
        sid_hex,
        label: text(&value["label"]),
        pty: value["ptystring"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        language: value["languagestring"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        codec,
        bitrate,
        protection,
        dls,
        mot_changed: value["mot"]["lastchange"].as_i64().unwrap_or(0),
        audio_errors: count("frameerrors") + count("rserrors") + count("aacerrors"),
        has_stream: value["url_mp3"].is_string(),
    })
}

/// Parse a `mux.json` body.
///
/// # Errors
/// The text is not a JSON object.
pub fn parse(body: &[u8]) -> Result<Mux, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|err| format!("mux.json: {err}"))?;
    if !doc.is_object() {
        return Err("mux.json is not an object".to_owned());
    }
    Ok(Mux {
        ensemble: Ensemble {
            label: text(&doc["ensemble"]["label"]),
            eid: hex_upper(&doc["ensemble"]["id"]),
            ecc: hex_upper(&doc["ensemble"]["ecc"]),
            short_label: short_label(&doc["ensemble"]["label"]),
        },
        services: doc["services"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(service)
            .collect(),
        snr: doc["demodulator"]["snr"].as_f64().unwrap_or(0.0),
        fic_crc_errors: doc["demodulator"]["fic"]["numcrcerrors"]
            .as_u64()
            .unwrap_or(0),
        freq_correction_hz: doc["demodulator"]["frequencycorrection"]
            .as_f64()
            .unwrap_or(0.0),
        time: ensemble_time(&doc["utctime"]),
        tii: doc["tii"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(tii)
            .take(MAX_TII)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCKED: &[u8] = include_bytes!("../../tests/dab/mux-locked.json");
    const EMPTY: &[u8] = include_bytes!("../../tests/dab/mux-nosignal.json");

    #[test]
    fn a_locked_ensemble_with_a_playing_service_parses() {
        let mux = parse(LOCKED).expect("parse");
        assert_eq!(mux.ensemble.label, "DR Deutschland");
        assert_eq!(
            (mux.ensemble.eid.as_str(), mux.ensemble.ecc.as_str()),
            ("D210", "E0")
        );
        assert!(mux.ensemble.known());
        assert_eq!(mux.services.len(), 3);
        assert!((mux.snr - 14.5).abs() < 1e-9);
        assert_eq!(mux.fic_crc_errors, 2);

        let first = &mux.services[0];
        assert_eq!(first.sid, 0xD210);
        assert_eq!(first.sid_hex, "D210");
        assert_eq!(first.label, "Deutschlandfunk");
        assert_eq!(first.pty, "Information");
        assert_eq!(first.codec, Codec::DabPlus);
        assert_eq!(first.bitrate, Some(72));
        assert_eq!(first.protection, "EEP 3-A");
        assert_eq!(
            first.dls.as_deref(),
            Some("Nachrichten: Bundestag debattiert")
        );
        assert_eq!(first.mot_changed, 1_790_000_000);
        assert_eq!(first.audio_errors, 3);
        assert!(first.has_stream);

        // A classic DAB service and a data service.
        assert_eq!(mux.services[1].codec, Codec::Dab);
        assert_eq!(mux.services[1].bitrate, Some(128));
        assert_eq!(mux.services[1].dls, None, "not decoded, no DLS");
        assert_eq!(mux.services[2].codec, Codec::Data);
        assert!(!mux.services[2].has_stream);
        assert_eq!(mux.services[2].sid_hex, "E0D2FF01");
    }

    #[test]
    fn audio_format_level_and_error_details_are_read() {
        let mux = parse(LOCKED).expect("parse");
        let first = &mux.services[0];
        assert_eq!(first.short_label, "Deutschl");
        assert_eq!(first.audio_mode, "AAC");
        assert_eq!(first.sample_rate, Some(48_000));
        assert_eq!(first.level, Some((1200, 1100)));
        assert_eq!(first.errors, (1, 2, 0));
        assert!(!first.xpad_error && !first.ca);
        assert_eq!(first.dls_time, 1_790_000_100);
        // A service that is not decoded has no audio format.
        let other = &mux.services[1];
        assert_eq!(other.audio_mode, "");
        assert_eq!((other.sample_rate, other.level), (None, None));
    }

    #[test]
    fn components_carry_their_subchannel() {
        let mux = parse(LOCKED).expect("parse");
        assert_eq!(mux.ensemble.short_label, "DRDE");
        let audio = &mux.services[0].components[0];
        assert!(audio.primary && !audio.ca);
        assert_eq!(
            (audio.transport.as_str(), audio.kind.as_str()),
            ("audio", "DAB+")
        );
        assert_eq!(
            (audio.subchannel, audio.bitrate, audio.cu, audio.start_cu),
            (Some(0), Some(72), Some(54), Some(0))
        );
        assert_eq!(audio.protection, "EEP 3-A");
        let data = &mux.services[2].components[0];
        assert_eq!(data.transport, "packetdata");
        assert_eq!((data.scid, data.bitrate), (Some(7), None));
    }

    #[test]
    fn ensemble_time_and_transmitter_ids_are_read() {
        let mux = parse(LOCKED).expect("parse");
        assert_eq!(
            mux.time,
            Some(EnsembleTime {
                utc: "2026-10-27T12:03".to_owned(),
                offset_h: 2.0
            })
        );
        assert!(mux.tii.is_empty());
        assert_eq!(parse(EMPTY).expect("parse").time, None);
        // Key names as welle-cli writes them.
        let body = br#"{"tii":[{"comb":3,"pattern":17,"delay":42,"delay_km":6.1},{"comb":1}],
            "services":[{"sid":"0x1","xpaderror":{"haserror":true,"announcedlen":4},
            "components":[{"caflag":true,"transportmode":"audio","ascty":"DAB+"}]}]}"#;
        let odd = parse(body).expect("parse");
        assert_eq!(
            odd.tii,
            [Tii {
                main: 17,
                sub: 3,
                delay: Some(42),
                delay_km: Some(6.1)
            }]
        );
        assert!(odd.services[0].ca && odd.services[0].xpad_error);
    }

    #[test]
    fn a_receiver_without_sync_is_empty_not_an_error() {
        let mux = parse(EMPTY).expect("parse");
        assert!(!mux.ensemble.known());
        assert!(mux.services.is_empty());
        assert_eq!(mux.snr, 0.0);
    }

    #[test]
    fn garbage_is_an_error_and_odd_shapes_are_tolerated() {
        assert!(parse(b"nope").is_err());
        assert!(parse(b"[1]").is_err());
        let odd = parse(br#"{"ensemble":{"label":"Plain ","id":"0xd218"},"services":[{"sid":"zz"},{"sid":"D218","label":" Radio "}]}"#)
            .expect("parse");
        assert_eq!(odd.ensemble.label, "Plain");
        assert_eq!(odd.ensemble.eid, "D218");
        assert_eq!(odd.services.len(), 1, "the unparsable sid is skipped");
        assert_eq!(odd.services[0].label, "Radio");
        assert_eq!(odd.services[0].codec, Codec::Data);
    }
}
