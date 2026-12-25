//! Reading readsb's `aircraft.json` (`--write-json`): one snapshot of every aircraft the decoder
//! currently tracks. Fields readsb leaves out (nothing heard yet) stay `None`; entries without a
//! valid ICAO address are skipped.

use serde_json::{Map, Value, json};

use crate::event::round5;

/// One tracked aircraft.
#[derive(Debug, Clone, PartialEq)]
pub struct Aircraft {
    /// 24-bit ICAO address, six lowercase hex digits (`~` prefix: non-ICAO address, e.g. TIS-B).
    pub icao: String,
    /// Flight id / callsign, trimmed.
    pub callsign: Option<String>,
    /// Barometric altitude in feet (`None` on the ground or unknown).
    pub alt_ft: Option<i64>,
    /// Reported as on the ground.
    pub on_ground: bool,
    /// Ground speed in knots.
    pub speed_kt: Option<f64>,
    /// Ground track in degrees (0..360).
    pub track_deg: Option<f64>,
    /// Barometric climb rate in feet per minute.
    pub vrate_fpm: Option<i64>,
    /// Geometric (GNSS) altitude in feet.
    pub alt_geom_ft: Option<i64>,
    /// Geometric climb rate in feet per minute (`baro_rate` is preferred when both are sent).
    pub geom_rate_fpm: Option<i64>,
    /// Indicated airspeed in knots.
    pub ias_kt: Option<f64>,
    /// True airspeed in knots.
    pub tas_kt: Option<f64>,
    /// Mach number.
    pub mach: Option<f64>,
    /// Position, degrees (both or neither).
    pub lat: Option<f64>,
    /// See `lat`.
    pub lon: Option<f64>,
    /// Mean signal level in dBFS (negative).
    pub rssi: Option<f64>,
    /// Mode A squawk (four octal digits).
    pub squawk: Option<String>,
    /// Emitter category (`A3`, `B2`, ...).
    pub category: Option<String>,
    /// Messages received from this aircraft.
    pub messages: u64,
    /// Seconds since the last message of any kind.
    pub seen_s: f64,
    /// Seconds since the last position.
    pub seen_pos_s: Option<f64>,
    /// Everything else readsb reports (autopilot, air data, attitude, quality, flags), already
    /// validated and under the event's field names; absent fields are not listed.
    pub details: Map<String, Value>,
}

/// A parsed `aircraft.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// readsb's clock when it wrote the file (Unix seconds).
    pub now: f64,
    /// Messages decoded since readsb started.
    pub messages: u64,
    pub aircraft: Vec<Aircraft>,
}

/// Parse the text of an `aircraft.json`.
///
/// # Errors
/// The text is not JSON or has no `aircraft` array.
pub fn parse_snapshot(text: &str) -> Result<Snapshot, String> {
    let doc: Value = serde_json::from_str(text).map_err(|err| format!("aircraft.json: {err}"))?;
    let list = doc["aircraft"]
        .as_array()
        .ok_or("aircraft.json has no aircraft array")?;
    Ok(Snapshot {
        now: doc["now"].as_f64().unwrap_or(0.0),
        messages: doc["messages"].as_u64().unwrap_or(0),
        aircraft: list.iter().filter_map(parse_aircraft).collect(),
    })
}

/// `hex` as a normalised ICAO address, if it is one.
fn icao_of(hex: &str) -> Option<String> {
    let (prefix, digits) = match hex.strip_prefix('~') {
        Some(rest) => ("~", rest),
        None => ("", hex),
    };
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("{prefix}{}", digits.to_ascii_lowercase()))
}

fn text_of(value: &Value, max: usize) -> Option<String> {
    let clean: String = value
        .as_str()?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn number(value: &Value, lo: f64, hi: f64) -> Option<f64> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && (lo..=hi).contains(v))
}

#[allow(clippy::cast_possible_truncation)]
fn rounded(value: &Value, lo: f64, hi: f64) -> Option<i64> {
    number(value, lo, hi).map(|v| v.round() as i64)
}

fn parse_aircraft(entry: &Value) -> Option<Aircraft> {
    let icao = icao_of(entry["hex"].as_str()?)?;
    // Both coordinates or none: half a position is of no use on a map.
    let (lat, lon) = match (
        number(&entry["lat"], -90.0, 90.0),
        number(&entry["lon"], -180.0, 180.0),
    ) {
        (Some(lat), Some(lon)) => (Some(round5(lat)), Some(round5(lon))),
        _ => (None, None),
    };
    Some(Aircraft {
        icao,
        callsign: text_of(&entry["flight"], 8),
        alt_ft: rounded(&entry["alt_baro"], -2_000.0, 100_000.0),
        on_ground: entry["alt_baro"].as_str() == Some("ground"),
        speed_kt: number(&entry["gs"], 0.0, 2_000.0),
        track_deg: number(&entry["track"], 0.0, 360.0),
        vrate_fpm: rounded(&entry["baro_rate"], -20_000.0, 20_000.0),
        alt_geom_ft: rounded(&entry["alt_geom"], -2_000.0, 100_000.0),
        geom_rate_fpm: rounded(&entry["geom_rate"], -20_000.0, 20_000.0),
        ias_kt: number(&entry["ias"], 0.0, 1_000.0),
        tas_kt: number(&entry["tas"], 0.0, 2_000.0),
        mach: number(&entry["mach"], 0.0, 10.0),
        lat,
        lon,
        rssi: number(&entry["rssi"], -100.0, 10.0),
        squawk: text_of(&entry["squawk"], 4),
        category: text_of(&entry["category"], 2),
        messages: entry["messages"].as_u64().unwrap_or(0),
        seen_s: number(&entry["seen"], 0.0, 1.0e6).unwrap_or(0.0),
        seen_pos_s: number(&entry["seen_pos"], 0.0, 1.0e6),
        details: details_of(entry),
    })
}

/// readsb's numeric fields beyond the basics: (readsb key, event key, range, decimals).
const NUMBERS: [(&str, &str, f64, f64, u32); 18] = [
    ("true_heading", "true_heading_deg", 0.0, 360.0, 1),
    ("mag_heading", "mag_heading_deg", 0.0, 360.0, 1),
    ("roll", "roll_deg", -180.0, 180.0, 1),
    ("track_rate", "track_rate_dps", -100.0, 100.0, 2),
    ("nav_qnh", "nav_qnh_hpa", 800.0, 1_200.0, 1),
    ("nav_heading", "nav_heading_deg", 0.0, 360.0, 1),
    (
        "nav_altitude_mcp",
        "nav_altitude_mcp_ft",
        -2_000.0,
        100_000.0,
        0,
    ),
    (
        "nav_altitude_fms",
        "nav_altitude_fms_ft",
        -2_000.0,
        100_000.0,
        0,
    ),
    // Wind and temperatures are computed by readsb, not sent by the aircraft.
    ("wd", "wind_dir_deg", 0.0, 360.0, 0),
    ("ws", "wind_speed_kt", 0.0, 500.0, 0),
    ("oat", "oat_c", -120.0, 80.0, 0),
    ("tat", "tat_c", -120.0, 120.0, 0),
    ("nic", "nic", 0.0, 11.0, 0),
    ("rc", "rc_m", 0.0, 100_000.0, 0),
    ("nac_p", "nac_p", 0.0, 11.0, 0),
    ("nac_v", "nac_v", 0.0, 4.0, 0),
    ("sil", "sil", 0.0, 3.0, 0),
    ("version", "adsb_version", 0.0, 7.0, 0),
];

/// Further small integers of the same kind.
const QUALITY: [&str; 3] = ["nic_baro", "gva", "sda"];

fn details_of(entry: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    for (from, to, lo, hi, decimals) in NUMBERS {
        if let Some(v) = number(&entry[from], lo, hi) {
            m.insert(to.into(), decimal(v, decimals));
        }
    }
    for key in QUALITY {
        if let Some(v) = number(&entry[key], 0.0, 15.0) {
            m.insert(key.into(), decimal(v, 0));
        }
    }
    for (from, to) in [("type", "source"), ("sil_type", "sil_type")] {
        if let Some(v) = text_of(&entry[from], 16) {
            m.insert(to.into(), json!(v));
        }
    }
    // "none" is the normal state and not worth a field.
    if let Some(state) = text_of(&entry["emergency"], 16).filter(|s| s != "none") {
        m.insert("emergency".into(), json!(state));
    }
    let modes: Vec<String> = entry["nav_modes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|mode| text_of(mode, 16))
        .take(8)
        .collect();
    if !modes.is_empty() {
        m.insert("nav_modes".into(), json!(modes));
    }
    // Flight status bits: only worth a field while set.
    for key in ["alert", "spi"] {
        if entry[key].as_u64() == Some(1) || entry[key].as_bool() == Some(true) {
            m.insert(key.into(), json!(true));
        }
    }
    m
}

/// `value` rounded to `decimals`; whole numbers stay integers in JSON.
#[allow(clippy::cast_possible_truncation)]
fn decimal(value: f64, decimals: u32) -> Value {
    if decimals == 0 {
        return json!(value.round() as i64);
    }
    let factor = 10f64.powi(decimals.cast_signed());
    json!((value * factor).round() / factor)
}

impl Aircraft {
    #[must_use]
    pub fn has_position(&self) -> bool {
        self.lat.is_some()
    }

    /// The emergency this aircraft signals: its ADS-B emergency state, else an emergency squawk.
    #[must_use]
    pub fn emergency(&self) -> Option<&str> {
        self.details
            .get("emergency")
            .and_then(Value::as_str)
            .or_else(|| {
                self.squawk
                    .as_deref()
                    .filter(|s| matches!(*s, "7500" | "7600" | "7700"))
            })
    }

    /// What the summary says about an emergency squawk or emergency / priority state.
    fn alert_words(&self) -> Option<String> {
        let state = self.details.get("emergency").and_then(Value::as_str);
        // The emergency squawk, if that is all or part of what is signalled.
        let squawk = self
            .squawk
            .as_deref()
            .filter(|s| matches!(*s, "7500" | "7600" | "7700"));
        let words = state.filter(|s| *s != "general").map(|s| match s {
            "lifeguard" => "LIFEGUARD".to_owned(),
            "minfuel" => "MINIMUM FUEL".to_owned(),
            "nordo" => "NO RADIO".to_owned(),
            "unlawful" => "UNLAWFUL INTERFERENCE".to_owned(),
            "downed" => "DOWNED AIRCRAFT".to_owned(),
            other => format!("STATE {other}"),
        });
        match (squawk, words) {
            (Some(code), Some(words)) => Some(format!("EMERGENCY {code} {words}")),
            (Some(code), None) => Some(format!("EMERGENCY {code}")),
            (None, Some(words)) => Some(words),
            (None, None) => state.map(|_| "EMERGENCY".to_owned()),
        }
    }

    /// The fields shared by events and the status document (absent means unknown).
    #[must_use]
    pub fn fields(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("icao".into(), json!(self.icao));
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                m.insert(key.into(), value);
            }
        };
        put("callsign", self.callsign.as_ref().map(|v| json!(v)));
        put("alt_ft", self.alt_ft.map(|v| json!(v)));
        put("on_ground", self.on_ground.then_some(json!(true)));
        put("speed_kt", self.speed_kt.map(|v| json!(round1(v))));
        put("track_deg", self.track_deg.map(|v| json!(round1(v))));
        put("vrate_fpm", self.vrate_fpm.map(|v| json!(v)));
        put("lat", self.lat.map(|v| json!(v)));
        put("lon", self.lon.map(|v| json!(v)));
        put("rssi", self.rssi.map(|v| json!(round1(v))));
        put("squawk", self.squawk.as_ref().map(|v| json!(v)));
        put("category", self.category.as_ref().map(|v| json!(v)));
        put("alt_geom_ft", self.alt_geom_ft.map(|v| json!(v)));
        put("geom_rate_fpm", self.geom_rate_fpm.map(|v| json!(v)));
        put("ias_kt", self.ias_kt.map(|v| json!(round1(v))));
        put("tas_kt", self.tas_kt.map(|v| json!(round1(v))));
        put(
            "mach",
            self.mach.map(|v| json!((v * 1000.0).round() / 1000.0)),
        );
        m.extend(self.details.clone());
        m
    }

    /// One line for the decoder history, e.g. `DLH123 35000 ft 451 kt 123°` (callsign, else ICAO).
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts = vec![self.callsign.clone().unwrap_or_else(|| self.icao.clone())];
        if self.on_ground {
            parts.push("ground".into());
        } else if let Some(alt) = self.alt_ft {
            parts.push(format!("{alt} ft"));
        }
        if let Some(speed) = self.speed_kt {
            parts.push(format!("{speed:.0} kt"));
        }
        if let Some(track) = self.track_deg {
            parts.push(format!("{track:.0}\u{b0}"));
        }
        parts.extend(self.alert_words());
        parts.join(" ")
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../../tests/adsb/aircraft-1.json");

    #[test]
    fn parses_the_fields_readsb_writes() {
        let snap = parse_snapshot(SAMPLE).expect("parse");
        assert_eq!(snap.messages, 4821);
        // The entry with a malformed address is skipped.
        assert_eq!(snap.aircraft.len(), 4);
        let dlh = &snap.aircraft[0];
        assert_eq!(dlh.icao, "3c6444");
        assert_eq!(dlh.callsign.as_deref(), Some("DLH123"));
        assert_eq!(dlh.alt_ft, Some(35_000));
        assert_eq!(dlh.speed_kt, Some(451.3));
        assert_eq!(dlh.lat, Some(51.12345));
        assert_eq!(dlh.vrate_fpm, Some(-64));
        assert_eq!(dlh.squawk.as_deref(), Some("1000"));
        assert_eq!(dlh.summary(), "DLH123 35000 ft 451 kt 123\u{b0}");
    }

    #[test]
    fn passes_the_extra_readsb_fields_through() {
        let snap = parse_snapshot(SAMPLE).expect("parse");
        let dlh = &snap.aircraft[0];
        assert_eq!(dlh.alt_geom_ft, Some(35_525));
        assert_eq!(dlh.ias_kt, Some(281.0));
        assert_eq!(dlh.tas_kt, Some(468.0));
        assert_eq!(dlh.mach, Some(0.812));
        // True and magnetic heading stay apart.
        assert_eq!(dlh.details["true_heading_deg"], 124.8);
        assert_eq!(dlh.details["mag_heading_deg"], 126.1);
        assert_eq!(dlh.details["source"], "adsb_icao");
        assert_eq!(dlh.details["nic"], 8);
        assert_eq!(dlh.geom_rate_fpm, Some(-32));
        let fields = dlh.fields();
        assert_eq!(fields["alt_geom_ft"], 35_525);
        assert_eq!(fields["mach"], 0.812);
        // Aircraft that sent none of them carry none.
        let bare = snap.aircraft[1].fields();
        assert!(!bare.contains_key("ias_kt") && !bare.contains_key("true_heading_deg"));
    }

    #[test]
    fn every_further_readsb_field_is_passed_on() {
        let snap = parse_snapshot(
            r#"{"aircraft":[{"hex":"abcdef","type":"mlat","emergency":"lifeguard",
            "true_heading":1,"mag_heading":2.04,"roll":-3.55,"track_rate":0.125,"nav_qnh":1013.2,
            "nav_heading":180,"nav_altitude_mcp":36000,"nav_altitude_fms":36016,
            "nav_modes":["autopilot","vnav"],"wd":270,"ws":42,"oat":-54,"tat":-27,"nic":8,"rc":186,
            "nac_p":9,"nac_v":2,"sil":3,"sil_type":"perhour","version":2,"nic_baro":1,"gva":2,
            "sda":2,"alert":1,"spi":1}]}"#,
        )
        .expect("parse");
        let f = snap.aircraft[0].fields();
        let expected = json!({
            "icao": "abcdef", "source": "mlat", "emergency": "lifeguard",
            "true_heading_deg": 1.0, "mag_heading_deg": 2.0, "roll_deg": -3.6,
            "track_rate_dps": 0.13, "nav_qnh_hpa": 1013.2, "nav_heading_deg": 180.0,
            "nav_altitude_mcp_ft": 36000, "nav_altitude_fms_ft": 36016,
            "nav_modes": ["autopilot", "vnav"], "wind_dir_deg": 270, "wind_speed_kt": 42,
            "oat_c": -54, "tat_c": -27, "nic": 8, "rc_m": 186, "nac_p": 9, "nac_v": 2, "sil": 3,
            "sil_type": "perhour", "adsb_version": 2, "nic_baro": 1, "gva": 2, "sda": 2,
            "alert": true, "spi": true,
        });
        assert_eq!(Value::Object(f), expected);
        assert_eq!(snap.aircraft[0].summary(), "abcdef LIFEGUARD");
    }

    #[test]
    fn absent_implausible_and_normal_values_add_no_field() {
        let snap = parse_snapshot(
            r#"{"aircraft":[{"hex":"abcdef","emergency":"none","alert":0,"spi":0,"nav_modes":[],
            "roll":999,"oat":"cold"},{"hex":"abcde0","squawk":"7600"}]}"#,
        )
        .expect("parse");
        assert_eq!(snap.aircraft[0].fields().len(), 1);
        assert_eq!(snap.aircraft[0].emergency(), None);
        assert_eq!(snap.aircraft[1].emergency(), Some("7600"));
        assert_eq!(snap.aircraft[1].summary(), "abcde0 EMERGENCY 7600");
    }

    #[test]
    fn partial_entries_keep_what_is_known() {
        let snap = parse_snapshot(SAMPLE).expect("parse");
        let bare = &snap.aircraft[1];
        assert_eq!(bare.icao, "4ca7b2");
        assert_eq!(bare.callsign, None);
        assert!(!bare.has_position());
        assert_eq!(bare.summary(), "4ca7b2");
        let ground = &snap.aircraft[2];
        assert!(ground.on_ground);
        assert_eq!(ground.alt_ft, None);
        assert_eq!(ground.summary(), "EZY45K ground 12 kt 270\u{b0}");
        // A latitude without a longitude is dropped.
        assert_eq!(snap.aircraft[3].icao, "~a0b1c2");
        assert!(!snap.aircraft[3].has_position());
    }

    #[test]
    fn fields_omit_what_is_unknown() {
        let snap = parse_snapshot(SAMPLE).expect("parse");
        let fields = snap.aircraft[1].fields();
        assert_eq!(fields["icao"], "4ca7b2");
        assert!(!fields.contains_key("callsign") && !fields.contains_key("lat"));
        assert_eq!(fields["rssi"], -21.4);
    }

    #[test]
    fn rejects_documents_without_an_aircraft_list() {
        assert!(parse_snapshot("not json").is_err());
        assert!(parse_snapshot(r#"{"now":1}"#).is_err());
        assert!(
            parse_snapshot(r#"{"now":1,"aircraft":[]}"#)
                .expect("empty")
                .aircraft
                .is_empty()
        );
    }
}
