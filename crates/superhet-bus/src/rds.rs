//! RDS state of a VFO, published as JSON on `sh.v1.dev.<dev>.rds.<vfo>`.
//!
//! One message is the complete decoded state of the VFO's station (not a delta): the daemon
//! publishes it on every change and repeats it about once a second while there is anything to
//! show, so a late subscriber catches up within a second. An empty state (everything `null`,
//! `synced:false`) tells consumers to clear their display (retune, mode change, signal lost).
//! The message is lossy live data on core NATS, like audio; the API forwards it unchanged as a
//! text frame on the audio WebSocket (`docs/protocol-audio.md`).
//!
//! Everything beyond the basic fields (alternative frequencies, RadioText Plus, clock, other
//! networks, ...) goes into a second message type, [`RdsDetailMessage`] (`rds_detail`), on the
//! same subject. Consumers that only know `rds` ignore it, so the basic message never changes
//! shape for them. It is complete too, repeated every few seconds, and cleared together with the
//! basic state by an empty `rds` message.

use serde::{Deserialize, Serialize};

/// Current message version.
pub const VERSION: u32 = 1;
/// Value of the `type` field.
pub const KIND: &str = "rds";
/// Largest message the API forwards (RadioText is at most 64 characters).
pub const MAX_LEN: usize = 2048;

/// Decoded RDS state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RdsMessage {
    /// Message version, [`VERSION`].
    pub v: u32,
    /// Always [`KIND`].
    #[serde(rename = "type")]
    pub kind: String,
    /// VFO the state belongs to.
    pub vfo: u32,
    /// The RDS block synchronisation currently holds (data is being received right now).
    pub synced: bool,
    /// Programme identification as four upper-case hex digits.
    pub pi: Option<String>,
    /// Programme type, 0..=31.
    pub pty: Option<u8>,
    /// Traffic programme flag.
    pub tp: Option<bool>,
    /// Traffic announcement flag.
    pub ta: Option<bool>,
    /// Music/speech switch: `true` = music.
    pub ms: Option<bool>,
    /// Programme service name, 8 characters.
    pub ps: Option<String>,
    /// RadioText, up to 64 characters.
    pub rt: Option<String>,
    /// Share of failed blocks in percent (0..=100) over the last ~10 seconds while the block
    /// sync held; absent until enough blocks have been seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bler: Option<u8>,
    /// Reception quality 0..=100 (100 minus `bler`, 0 without block sync); absent together with
    /// `bler`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
}

impl RdsMessage {
    /// An empty state for `vfo`.
    #[must_use]
    pub fn empty(vfo: u32) -> Self {
        Self {
            v: VERSION,
            kind: KIND.to_owned(),
            vfo,
            synced: false,
            pi: None,
            pty: None,
            tp: None,
            ta: None,
            ms: None,
            ps: None,
            rt: None,
            bler: None,
            quality: None,
        }
    }

    /// True if there is nothing to show.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.synced
            && self.pi.is_none()
            && self.pty.is_none()
            && self.tp.is_none()
            && self.ta.is_none()
            && self.ms.is_none()
            && self.ps.is_none()
            && self.rt.is_none()
            && self.quality.is_none()
    }

    /// Serialise to JSON.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        // A struct of strings, numbers and booleans always serialises.
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Parse and validate a message.
    ///
    /// # Errors
    /// A reason for malformed JSON, unknown fields, a wrong version or type, or out-of-range
    /// values.
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        if data.len() > MAX_LEN {
            return Err("rds message too large".into());
        }
        let msg: Self =
            serde_json::from_slice(data).map_err(|e| format!("malformed rds message: {e}"))?;
        if msg.v != VERSION {
            return Err(format!("unsupported rds message version {}", msg.v));
        }
        if msg.kind != KIND {
            return Err("not an rds message".into());
        }
        if msg.pty.is_some_and(|p| p > 31) {
            return Err("pty out of range".into());
        }
        if msg.bler.is_some_and(|b| b > 100) || msg.quality.is_some_and(|q| q > 100) {
            return Err("bler or quality out of range".into());
        }
        if msg
            .pi
            .as_ref()
            .is_some_and(|p| p.len() != 4 || !p.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("pi is not four hex digits".into());
        }
        Ok(msg)
    }
}

/// Value of the `type` field of [`RdsDetailMessage`].
pub const DETAIL_KIND: &str = "rds_detail";
/// Largest detail message the API forwards.
pub const MAX_DETAIL_LEN: usize = 16_384;

/// Decoder identification flags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsDi {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artificial_head: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_pty: Option<bool>,
}

/// Programme item number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsPin {
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

/// Clock time of the station.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsClock {
    /// UTC in seconds since 1970, as sent in the last clock group.
    pub unix_s: i64,
    /// Local time offset in minutes.
    pub offset_min: i16,
    /// Seconds since that group was received.
    #[serde(default)]
    pub age_s: u32,
}

/// One alternative frequency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsAf {
    pub khz: u32,
    /// Regional variant of the programme (method B).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub regional: bool,
}

/// Alternative frequencies announced for one transmitter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsAfList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuned_khz: Option<u32>,
    /// `true`: method B, `false`: method A.
    #[serde(default)]
    pub method_b: bool,
    pub entries: Vec<RdsAf>,
}

/// Another network announced by enhanced other networks information.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsOtherNetwork {
    /// Four upper-case hex digits.
    pub pi: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ps: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pty: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ta: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<RdsPin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linkage: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub af_khz: Vec<u32>,
    /// `[this network's kHz, the other network's kHz]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mapped_khz: Vec<(u32, u32)>,
}

/// One RadioText Plus tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsTag {
    /// Content type 1..=63 (1 title, 4 artist, ...).
    pub content: u8,
    pub text: String,
}

/// RadioText Plus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsRtPlus {
    pub running: bool,
    pub tags: Vec<RdsTag>,
}

/// An open data application the station announces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsOda {
    /// Group type that carries it, `"11A"`; `"0A"` when it has no group of its own.
    pub group: String,
    /// Application identification, four upper-case hex digits.
    pub aid: String,
}

/// Number of groups received of one type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsGroupCount {
    /// `"0A"` to `"15B"`.
    pub group: String,
    pub count: u32,
}

/// Block statistics since the VFO was tuned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsBlocks {
    pub good: u64,
    pub bad: u64,
    /// Part of `good` that needed an error correction.
    pub corrected: u64,
}

/// Extended RDS state of a VFO. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdsDetailMessage {
    /// Message version, [`VERSION`].
    pub v: u32,
    /// Always [`DETAIL_KIND`].
    #[serde(rename = "type")]
    pub kind: String,
    pub vfo: u32,
    #[serde(default)]
    pub di: RdsDi,
    /// Extended country code, two upper-case hex digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ecc: Option<String>,
    /// Language code of group 1A.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<RdsPin>,
    /// Programme type name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptyn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<RdsClock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub af: Vec<RdsAfList>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub eon: Vec<RdsOtherNetwork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rt_plus: Option<RdsRtPlus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oda: Vec<RdsOda>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<RdsGroupCount>,
    #[serde(default)]
    pub blocks: RdsBlocks,
}

impl RdsDetailMessage {
    /// An empty detail state for `vfo`.
    #[must_use]
    pub fn empty(vfo: u32) -> Self {
        Self {
            v: VERSION,
            kind: DETAIL_KIND.to_owned(),
            vfo,
            ..Self::default()
        }
    }

    /// Serialise to JSON.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Parse and validate a message. Unknown fields are ignored so that newer daemons can add
    /// information.
    ///
    /// # Errors
    /// A reason for malformed or oversized JSON, or a wrong version or type.
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        if data.len() > MAX_DETAIL_LEN {
            return Err("rds detail message too large".into());
        }
        let msg: Self = serde_json::from_slice(data)
            .map_err(|e| format!("malformed rds detail message: {e}"))?;
        if msg.v != VERSION {
            return Err(format!("unsupported rds message version {}", msg.v));
        }
        if msg.kind != DETAIL_KIND {
            return Err("not an rds detail message".into());
        }
        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> RdsMessage {
        RdsMessage {
            synced: true,
            pi: Some("D3C2".into()),
            pty: Some(10),
            tp: Some(true),
            ta: Some(false),
            ms: Some(true),
            ps: Some("SUPERHET".into()),
            rt: Some("Now playing: Ünïcode ✓".into()),
            bler: Some(12),
            quality: Some(88),
            ..RdsMessage::empty(3)
        }
    }

    #[test]
    fn round_trips_and_has_the_documented_shape() {
        let msg = full();
        let bytes = msg.encode();
        assert_eq!(RdsMessage::parse(&bytes), Ok(msg));
        let json: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(json["v"], 1);
        assert_eq!(json["type"], "rds");
        assert_eq!(json["vfo"], 3);
        assert_eq!(json["ps"], "SUPERHET");
        assert_eq!(json["bler"], 12);
        assert_eq!(json["quality"], 88);
        let empty = RdsMessage::empty(3);
        assert!(empty.is_empty() && !full().is_empty());
        let json: serde_json::Value = serde_json::from_slice(&empty.encode()).expect("json");
        assert!(json["ps"].is_null() && json["pi"].is_null());
    }

    #[test]
    fn rejects_bad_messages() {
        let ok = full().encode();
        let text = String::from_utf8(ok).expect("utf8");
        for bad in [
            text.replace("\"v\":1", "\"v\":2"),
            text.replace("\"rds\"", "\"audio\""),
            text.replace("\"pty\":10", "\"pty\":32"),
            text.replace("D3C2", "D3C"),
            text.replace("D3C2", "D3CG"),
            text.replace("{", "{\"extra\":1,"),
            "nope".into(),
        ] {
            assert!(RdsMessage::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(RdsMessage::parse(&vec![b' '; MAX_LEN + 1]).is_err());
        assert!(RdsMessage::parse(text.replace("\"bler\":12", "\"bler\":101").as_bytes()).is_err());
    }

    #[test]
    fn detail_messages_round_trip_and_tolerate_additions() {
        let mut msg = RdsDetailMessage::empty(2);
        msg.ecc = Some("E0".into());
        msg.af = vec![RdsAfList {
            tuned_khz: Some(98_400),
            method_b: true,
            entries: vec![RdsAf {
                khz: 89_100,
                regional: false,
            }],
        }];
        let text = String::from_utf8(msg.encode()).expect("utf8");
        assert!(text.contains("\"type\":\"rds_detail\""));
        assert!(!text.contains("regional") && !text.contains("clock"));
        assert_eq!(RdsDetailMessage::parse(text.as_bytes()), Ok(msg));
        let newer = text.replace("{\"v\"", "{\"new\":1,\"v\"");
        assert!(RdsDetailMessage::parse(newer.as_bytes()).is_ok());
        let minimal = br#"{"v":1,"type":"rds_detail","vfo":2}"#;
        assert_eq!(
            RdsDetailMessage::parse(minimal),
            Ok(RdsDetailMessage::empty(2))
        );
        // Neither parser takes the other's messages.
        assert!(RdsMessage::parse(text.as_bytes()).is_err());
        assert!(RdsDetailMessage::parse(&full().encode()).is_err());
    }

    #[test]
    fn quality_fields_are_optional() {
        // Messages of daemons that predate the fields still parse.
        let old = r#"{"v":1,"type":"rds","vfo":1,"synced":true,"pi":null,"pty":null,"tp":null,"ta":null,"ms":null,"ps":null,"rt":null}"#;
        let msg = RdsMessage::parse(old.as_bytes()).expect("old message");
        assert_eq!((msg.bler, msg.quality), (None, None));
        let text = String::from_utf8(RdsMessage::empty(1).encode()).expect("utf8");
        assert!(!text.contains("bler") && !text.contains("quality"));
    }
}
