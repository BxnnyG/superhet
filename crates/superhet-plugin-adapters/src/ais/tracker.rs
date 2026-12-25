//! The vessel memory behind the AIS plugin: merges what the messages of one MMSI tell (position
//! reports and static data arrive separately and minutes apart), and decides which of them become
//! `ais.vessel` events.
//!
//! A busy harbour sends thousands of position reports a minute, and every event is stored in the
//! decoder history, so events are rationed like the ADS-B plugin's: one the first time a vessel is
//! heard, one when it first gets a position, one when its static data (name, type, destination)
//! arrives or changes, and then at most one per vessel per `event_interval` while it keeps
//! sending positions. Every event carries everything known about the vessel (merged), so the map
//! can be rebuilt from the newest event per MMSI.
//!
//! Binary and safety related messages (types 6, 8, 12, 14) become `ais.message` events of their
//! own. They are rationed per station and payload: a safety text is repeated at most once a minute,
//! an unchanged or raw payload at most every `event_interval`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::payload::{
    Class, Dims, Extra, Fragments, Message, aton_type_text, decode, epfd_text, parse_sentence,
    ship_type_text, status_text,
};
use crate::event::{event, truncate};

/// Vessels remembered at most; the least recently heard go first.
const MAX_VESSELS: usize = 8192;
/// A vessel not heard for this long is forgotten when the memory is full.
const FORGET_AFTER: Duration = Duration::from_secs(3600);

/// Rationing entries of `ais.message` events at most.
const MAX_MESSAGE_KEYS: usize = 4096;
/// An unchanged safety text is reported again after this long.
const SAFETY_REPEAT: Duration = Duration::from_secs(60);

/// MMSI, message type, DAC, FID and what tells apart payloads a station sends in turns: the
/// safety text and its recipient, or the place a weather report was measured.
type MessageKey = (u32, u8, u16, u8, String);

/// Everything known about one vessel.
#[derive(Debug, Default, Clone, PartialEq)]
struct Record {
    class: Class,
    status: Option<u8>,
    lat: Option<f64>,
    lon: Option<f64>,
    sog_kn: Option<f64>,
    cog_deg: Option<f64>,
    heading_deg: Option<u16>,
    altitude_m: Option<u16>,
    name: Option<String>,
    callsign: Option<String>,
    imo: Option<u32>,
    ship_type: Option<u8>,
    destination: Option<String>,
    eta: Option<String>,
    draught_m: Option<f64>,
    length_m: Option<u16>,
    beam_m: Option<u16>,
    dims: Option<Dims>,
    mothership_mmsi: Option<u32>,
    rot_deg_min: Option<f64>,
    accuracy: Option<bool>,
    raim: Option<bool>,
    epfd: Option<u8>,
    ais_version: Option<u8>,
    maneuver: Option<bool>,
    utc: Option<String>,
    virtual_aton: Option<bool>,
    off_position: Option<bool>,
    /// Level of the last message with one, dB relative to the receiver's full scale.
    signal_db: Option<f64>,
    ppm: Option<f64>,
    /// Bit `n` set: a message of type `n` was heard (types go up to 27).
    msg_types: u32,
    /// Messages of this vessel decoded since the adapter started.
    messages: u64,
}

struct Vessel {
    record: Record,
    last_seen: Instant,
    last_emit: Option<Instant>,
}

/// What a message changed that is worth an event of its own.
struct Delta {
    new_position: bool,
    new_static: bool,
}

impl Record {
    fn merge(&mut self, m: &Message) -> Delta {
        let had_position = self.lat.is_some();
        // Type 11 does not say what kind of station sends it (nor how it moves).
        if m.msg_type != 11 {
            self.class = m.class;
        }
        if m.mothership_mmsi.is_some() {
            self.mothership_mmsi = m.mothership_mmsi;
        }
        self.messages += 1;
        if m.msg_type < 32 {
            self.msg_types |= 1 << m.msg_type;
        }
        if matches!(m.msg_type, 1..=3) {
            self.rot_deg_min = m.rot_deg_min;
            self.maneuver = m.maneuver;
        }
        self.accuracy = m.accuracy.or(self.accuracy);
        self.raim = m.raim.or(self.raim);
        self.epfd = m.epfd.or(self.epfd);
        self.ais_version = m.ais_version.or(self.ais_version);
        self.virtual_aton = m.virtual_aton.or(self.virtual_aton);
        if m.msg_type == 21 {
            self.off_position = m.off_position;
        }
        if m.utc.is_some() {
            self.utc.clone_from(&m.utc);
        }
        if m.dims.is_some() {
            self.dims = m.dims;
        }
        let mut new_static = false;
        let mut set_text = |slot: &mut Option<String>, value: &Option<String>| {
            if value.is_some() && slot != value {
                new_static = true;
                slot.clone_from(value);
            }
        };
        set_text(&mut self.name, &m.name);
        set_text(&mut self.callsign, &m.callsign);
        set_text(&mut self.destination, &m.destination);
        set_text(&mut self.eta, &m.eta);
        if m.ship_type.is_some() && self.ship_type != m.ship_type {
            new_static = true;
            self.ship_type = m.ship_type;
        }
        if let (Some(lat), Some(lon)) = (m.lat, m.lon) {
            // 0/0 is what transponders without a fix send; nobody sails there.
            if lat != 0.0 || lon != 0.0 {
                self.lat = Some(lat);
                self.lon = Some(lon);
            }
        }
        if m.status.is_some() {
            self.status = m.status;
        }
        if m.msg_type != 11 && (m.sog_kn.is_some() || m.lat.is_some()) {
            self.sog_kn = m.sog_kn;
            self.cog_deg = m.cog_deg;
            self.heading_deg = m.heading_deg;
        }
        if m.altitude_m.is_some() {
            self.altitude_m = m.altitude_m;
        }
        if m.imo.is_some() {
            self.imo = m.imo;
        }
        if m.draught_m.is_some() {
            self.draught_m = m.draught_m;
        }
        if m.length_m.is_some() {
            self.length_m = m.length_m;
            self.beam_m = m.beam_m;
        }
        Delta {
            new_position: !had_position && self.lat.is_some(),
            new_static,
        }
    }

    fn data(&self, mmsi: u32) -> Map<String, Value> {
        let mut d = Map::new();
        d.insert("mmsi".into(), json!(mmsi));
        d.insert("class".into(), json!(self.class.code()));
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                d.insert(key.into(), value);
            }
        };
        put("name", self.name.as_ref().map(|v| json!(v)));
        put("callsign", self.callsign.as_ref().map(|v| json!(v)));
        put("imo", self.imo.map(|v| json!(v)));
        if self.class == Class::Aton {
            put("aton_type", self.ship_type.map(|v| json!(v)));
            put(
                "aton_type_text",
                self.ship_type.map(|v| json!(aton_type_text(v))),
            );
        } else {
            put("ship_type", self.ship_type.map(|v| json!(v)));
            put(
                "ship_type_text",
                self.ship_type.map(|v| json!(ship_type_text(v))),
            );
        }
        put("status", self.status.map(|v| json!(v)));
        put("status_text", self.status.map(|v| json!(status_text(v))));
        put("lat", self.lat.map(|v| json!(v)));
        put("lon", self.lon.map(|v| json!(v)));
        put("sog_kn", self.sog_kn.map(|v| json!(v)));
        put(
            "sog_kmh",
            self.sog_kn
                .map(|v| json!((v * 1.852 * 10.0).round() / 10.0)),
        );
        put("cog_deg", self.cog_deg.map(|v| json!(v)));
        put("heading_deg", self.heading_deg.map(|v| json!(v)));
        put("altitude_m", self.altitude_m.map(|v| json!(v)));
        put("destination", self.destination.as_ref().map(|v| json!(v)));
        put("eta", self.eta.as_ref().map(|v| json!(v)));
        put("draught_m", self.draught_m.map(|v| json!(v)));
        put("length_m", self.length_m.map(|v| json!(v)));
        put("beam_m", self.beam_m.map(|v| json!(v)));
        put("dim_bow_m", self.dims.map(|d| json!(d.bow)));
        put("dim_stern_m", self.dims.map(|d| json!(d.stern)));
        put("dim_port_m", self.dims.map(|d| json!(d.port)));
        put("dim_starboard_m", self.dims.map(|d| json!(d.starboard)));
        put("mothership_mmsi", self.mothership_mmsi.map(|v| json!(v)));
        put("rot_deg_min", self.rot_deg_min.map(|v| json!(v)));
        let types: Vec<u32> = (0..32).filter(|n| self.msg_types & (1 << n) != 0).collect();
        put("accuracy_high", self.accuracy.map(|v| json!(v)));
        put("raim", self.raim.map(|v| json!(v)));
        put("epfd", self.epfd.map(|v| json!(epfd_text(v))));
        put("ais_version", self.ais_version.map(|v| json!(v)));
        put("maneuver", self.maneuver.map(|v| json!(v)));
        put("utc", self.utc.as_ref().map(|v| json!(v)));
        put("virtual_aton", self.virtual_aton.map(|v| json!(v)));
        put("off_position", self.off_position.map(|v| json!(v)));
        put("signal_db", self.signal_db.map(|v| json!(v)));
        put("ppm", self.ppm.map(|v| json!(v)));
        put("msg_types", (!types.is_empty()).then(|| json!(types)));
        put("messages", Some(json!(self.messages)));
        d.insert("summary".into(), json!(truncate(&self.summary(mmsi), 256)));
        d
    }

    fn summary(&self, mmsi: u32) -> String {
        let mut out = match &self.name {
            Some(name) => format!("{name} ({mmsi})"),
            None => format!("MMSI {mmsi}"),
        };
        if let Some(sog) = self.sog_kn {
            out.push_str(&format!(" {sog:.1} kn"));
        }
        if let Some(cog) = self.cog_deg {
            out.push_str(&format!(" {cog:.0}°"));
        }
        out
    }
}

/// The vessels heard so far and the event rationing.
pub struct Tracker {
    interval: Duration,
    fragments: Fragments,
    vessels: HashMap<u32, Vessel>,
    /// What was last reported per station and payload, and when.
    messages: HashMap<MessageKey, (Value, Instant)>,
}

impl Tracker {
    #[must_use]
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            fragments: Fragments::default(),
            vessels: HashMap::new(),
            messages: HashMap::new(),
        }
    }

    /// Vessels in memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.vessels.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.vessels.is_empty()
    }

    /// One output line of AIS-catcher at the current time.
    pub fn line(&mut self, line: &str) -> Option<Value> {
        self.line_at(line, Instant::now())
    }

    /// One output line of AIS-catcher; the event it makes due, if any.
    pub fn line_at(&mut self, line: &str, now: Instant) -> Option<Value> {
        let sentence = parse_sentence(line)?;
        let (payload, fill) = self.fragments.push(sentence)?;
        let message = decode(&payload, fill)?;
        let signal = signal_of(line);
        if let Some(extra) = &message.extra {
            return self.message_event(&message, extra, signal, now);
        }
        let vessel = self.vessels.entry(message.mmsi).or_insert_with(|| Vessel {
            record: Record::default(),
            last_seen: now,
            last_emit: None,
        });
        vessel.last_seen = now;
        let delta = vessel.record.merge(&message);
        if let Some((level, ppm)) = signal {
            vessel.record.signal_db = Some(level);
            vessel.record.ppm = Some(ppm);
        }
        let due = match vessel.last_emit {
            None => true,
            Some(at) => {
                delta.new_position
                    || delta.new_static
                    || (message.lat.is_some() && now.duration_since(at) >= self.interval)
            }
        };
        if !due {
            return None;
        }
        vessel.last_emit = Some(now);
        let data = vessel.record.data(message.mmsi);
        self.trim(now);
        Some(event("ais.vessel", data))
    }

    /// A binary or safety message. It does not create a vessel (it says nothing about what the
    /// sender is), only counts for one that is known.
    fn message_event(
        &mut self,
        m: &Message,
        extra: &Extra,
        signal: Option<(f64, f64)>,
        now: Instant,
    ) -> Option<Value> {
        let mut name = None;
        if let Some(vessel) = self.vessels.get_mut(&m.mmsi) {
            vessel.last_seen = now;
            vessel.record.messages += 1;
            vessel.record.msg_types |= 1 << m.msg_type;
            name.clone_from(&vessel.record.name);
        }
        let mut d = Map::new();
        d.insert("mmsi".into(), json!(m.mmsi));
        d.insert("msg_type".into(), json!(m.msg_type));
        let who = match &name {
            Some(name) => format!("{name} ({})", m.mmsi),
            None => format!("MMSI {}", m.mmsi),
        };
        if let Some(name) = name {
            d.insert("name".into(), json!(name));
        }
        // What decides whether this is news.
        let (key, content, repeat_after, summary) = match extra {
            Extra::Safety { dest, text } => {
                d.insert("safety".into(), json!(true));
                d.insert("text".into(), json!(text));
                if let Some(dest) = dest {
                    d.insert("dest_mmsi".into(), json!(dest));
                }
                (
                    (m.mmsi, m.msg_type, 0, 0, json!([dest, text]).to_string()),
                    Value::Null,
                    SAFETY_REPEAT,
                    format!("SAFETY {who}: {text}"),
                )
            }
            Extra::Binary {
                dest,
                dac,
                fid,
                data,
                bits,
                app,
            } => {
                if let Some(dest) = dest {
                    d.insert("dest_mmsi".into(), json!(dest));
                }
                d.insert("dac".into(), json!(dac));
                d.insert("fid".into(), json!(fid));
                let (content, summary) = match app {
                    Some(app) => {
                        d.insert("app".into(), json!(app.name));
                        d.insert(app.key.into(), app.value.clone());
                        (app.value.clone(), format!("{who}: {}", app.name))
                    }
                    None => {
                        d.insert("data".into(), json!(truncate(data, 512)));
                        d.insert("data_bits".into(), json!(bits));
                        (
                            Value::Null,
                            format!("{who}: binary message DAC {dac} FI {fid}"),
                        )
                    }
                };
                let site = json!([content.get("lat"), content.get("lon")]).to_string();
                (
                    (m.mmsi, m.msg_type, *dac, *fid, site),
                    content,
                    self.interval,
                    summary,
                )
            }
        };
        let news = match self.messages.get(&key) {
            None => true,
            Some((last, at)) => *last != content || now.duration_since(*at) >= repeat_after,
        };
        if !news {
            return None;
        }
        if self.messages.len() >= MAX_MESSAGE_KEYS {
            self.messages.clear();
        }
        self.messages.insert(key, (content, now));
        if let Some((level, ppm)) = signal {
            d.insert("signal_db".into(), json!(level));
            d.insert("ppm".into(), json!(ppm));
        }
        d.insert("summary".into(), json!(truncate(&summary, 256)));
        Some(event("ais.message", d))
    }

    fn trim(&mut self, now: Instant) {
        if self.vessels.len() <= MAX_VESSELS {
            return;
        }
        self.vessels
            .retain(|_, v| now.duration_since(v.last_seen) < FORGET_AFTER);
        while self.vessels.len() > MAX_VESSELS {
            let Some(oldest) = self
                .vessels
                .iter()
                .min_by_key(|(_, v)| v.last_seen)
                .map(|(mmsi, _)| *mmsi)
            else {
                return;
            };
            self.vessels.remove(&oldest);
        }
    }
}

/// The level and frequency offset AIS-catcher appends to a sentence with `-o 2 -M D`:
/// `... ( MSG: 1, REPEAT: 0, MMSI: 1, signalpower: -12.5, ppm: 0.3)`.
fn signal_of(line: &str) -> Option<(f64, f64)> {
    let (_, rest) = line.split_once("signalpower: ")?;
    let (level, rest) = rest.split_once(", ppm: ")?;
    let ppm = rest.split([',', ')']).next()?;
    let parse = |t: &str| -> Option<f64> {
        let v: f64 = t.trim().parse().ok()?;
        v.is_finite().then_some((v * 10.0).round() / 10.0)
    };
    Some((parse(level)?, parse(ppm)?))
}

#[cfg(test)]
mod tests {
    use super::super::payload::testing::{
        class_b_static, position_report, static_report, utc_report,
    };
    use super::*;

    const INTERVAL: Duration = Duration::from_secs(60);

    fn feed(t: &mut Tracker, line: &str, now: Instant) -> Option<Value> {
        t.line_at(line, now)
    }

    #[test]
    fn rations_position_events_per_vessel() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let r1 = position_report(244_670_316, 52.0, 4.0, 100, 900);
        let first = feed(&mut t, &r1, at(0)).expect("first report");
        assert_eq!(first["type"], "ais.vessel");
        assert_eq!(first["data"]["mmsi"], 244_670_316);
        assert_eq!(first["data"]["sog_kn"], 10.0);
        assert_eq!(first["data"]["sog_kmh"], 18.5);
        assert!(feed(&mut t, &r1, at(10)).is_none());
        assert!(feed(&mut t, &r1, at(59)).is_none());
        assert!(feed(&mut t, &r1, at(61)).is_some());
        // Another vessel is rationed on its own.
        let other = position_report(211_000_001, 53.0, 5.0, 0, 0);
        assert!(feed(&mut t, &other, at(62)).is_some());
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn static_data_is_merged_into_the_next_events() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let report = position_report(244_670_316, 52.0, 4.0, 123, 2704);
        assert!(feed(&mut t, &report, t0).is_some());
        let lines = static_report(244_670_316, "EVER GIVEN", "NLRTM");
        assert!(feed(&mut t, &lines[0], t0).is_none());
        let named = feed(&mut t, &lines[1], t0).expect("name is news");
        let d = &named["data"];
        assert_eq!(d["name"], "EVER GIVEN");
        assert_eq!(d["ship_type_text"], "Cargo");
        assert_eq!(d["destination"], "NLRTM");
        assert_eq!(d["length_m"], 400);
        // The position of the earlier report is part of it.
        assert_eq!(d["lat"], 52.0);
        assert_eq!(d["summary"], "EVER GIVEN (244670316) 12.3 kn 270°");
        // Reference point, rate of turn and which message types were heard are part of it too.
        assert_eq!(d["dim_bow_m"], 300);
        assert_eq!(d["dim_stern_m"], 100);
        assert_eq!(d["dim_port_m"], 20);
        assert_eq!(d["dim_starboard_m"], 38);
        assert_eq!(d["rot_deg_min"], 0.0);
        assert_eq!(d["msg_types"], json!([1, 5]));
        assert_eq!(d["messages"], 2);
        // The same static data again is no news.
        assert!(feed(&mut t, &lines[0], t0).is_none());
        assert!(feed(&mut t, &lines[1], t0).is_none());
    }

    #[test]
    fn a_vessel_first_heard_by_static_data_announces_its_first_position() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let lines = static_report(244_670_316, "NO FIX YET", "ROTTERDAM");
        assert!(feed(&mut t, &lines[0], t0).is_none());
        let e = feed(&mut t, &lines[1], t0).expect("first sight");
        assert!(e["data"].get("lat").is_none());
        let report = position_report(244_670_316, 51.9, 4.1, 5, 10);
        let e = feed(&mut t, &report, t0 + Duration::from_secs(1)).expect("first position");
        assert_eq!(e["data"]["lat"], 51.9);
        assert_eq!(e["data"]["name"], "NO FIX YET");
    }

    #[test]
    fn a_utc_response_changes_neither_class_nor_movement() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let mmsi = 211_123_456;
        assert!(feed(&mut t, &class_b_static(mmsi, 0), t0).is_some());
        let report = position_report(244_670_316, 52.0, 4.0, 100, 900);
        assert!(feed(&mut t, &report, t0).is_some());
        let e = feed(&mut t, &utc_report(11, mmsi, 54.0, 8.0), t0).expect("first position");
        assert_eq!(e["data"]["class"], "B");
        let later = t0 + INTERVAL;
        let e = feed(&mut t, &utc_report(11, 244_670_316, 52.1, 4.0), later).expect("due");
        assert_eq!(e["data"]["sog_kn"], 10.0);
    }

    #[test]
    fn null_island_is_not_a_position() {
        let mut t = Tracker::new(INTERVAL);
        let e = feed(
            &mut t,
            &position_report(244_000_002, 0.0, 0.0, 0, 0),
            Instant::now(),
        )
        .expect("heard");
        assert!(e["data"].get("lat").is_none());
    }

    #[test]
    fn garbage_lines_make_no_events() {
        let mut t = Tracker::new(INTERVAL);
        let now = Instant::now();
        assert!(feed(&mut t, "AIS-catcher (build 1)", now).is_none());
        assert!(feed(&mut t, "!AIVDM,1,1,,A,zz,0*00", now).is_none());
        assert!(t.is_empty());
    }

    // Published sentences from gpsd's test/sample.aivdm.
    const SAFETY: &str = "!AIVDM,1,1,,A,>5?Per18=HB1U:1@E=B0m<L,2*51";
    const MET_FIRST: &str =
        "!AIVDM,2,1,9,B,8>j`;MP0GhRHI1S`CrTW2?u2Ot1owwnews0F003wwwwwww0001wwwwwwwwh0,0*02";
    const MET_SECOND: &str = "!AIVDM,2,2,9,B,00,4*18";

    #[test]
    fn safety_text_is_an_event_of_its_own_and_not_repeated_at_once() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let e = feed(&mut t, SAFETY, t0).expect("safety");
        assert_eq!(e["type"], "ais.message");
        assert_eq!(e["data"]["safety"], true);
        assert_eq!(e["data"]["text"], "RCVD YR TEST MSG");
        assert_eq!(
            e["data"]["summary"],
            "SAFETY MMSI 351809000: RCVD YR TEST MSG"
        );
        // Nothing is made up about the sender.
        assert!(t.is_empty());
        assert!(feed(&mut t, SAFETY, t0 + Duration::from_secs(10)).is_none());
        assert!(feed(&mut t, SAFETY, t0 + SAFETY_REPEAT).is_some());
    }

    fn safety(mmsi: u32, text: &str) -> String {
        use super::super::payload::testing::{push, push_text, sentences};
        let mut b = Vec::new();
        push(&mut b, 14, 6);
        push(&mut b, 0, 2);
        push(&mut b, u64::from(mmsi), 30);
        push(&mut b, 0, 2);
        push_text(&mut b, text, text.len());
        sentences(&b, "", 60).remove(0)
    }

    /// A DAC 1, FI 31 report measured at `lat`/`lon`, everything else "not available".
    fn weather_at(lat: f64, lon: f64) -> String {
        use super::super::payload::testing::{push, push_signed, sentences};
        let mut b = Vec::new();
        push(&mut b, 8, 6);
        push(&mut b, 0, 2);
        push(&mut b, 2_655_000, 30);
        push(&mut b, 0, 2);
        push(&mut b, 1, 10);
        push(&mut b, 31, 6);
        push_signed(&mut b, (lon * 60_000.0).round() as i64, 25);
        push_signed(&mut b, (lat * 60_000.0).round() as i64, 24);
        while b.len() < 360 {
            b.push(1);
        }
        sentences(&b, "", 80).remove(0)
    }

    #[test]
    fn alternating_texts_and_sites_stay_rationed() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let lines = [
            safety(211_000_001, "ONE"),
            safety(211_000_001, "TWO"),
            weather_at(57.0, 11.0),
            weather_at(58.0, 12.0),
        ];
        for line in &lines {
            assert!(feed(&mut t, line, t0).is_some(), "{line}");
        }
        for line in &lines {
            assert!(
                feed(&mut t, line, t0 + Duration::from_secs(5)).is_none(),
                "{line}"
            );
        }
    }

    #[test]
    fn weather_message_values() {
        // gpsd's decoding of the same sentences, converted: 17 kn, airtemp 14 (0.1 C),
        // pressure 214 (+799 hPa), water level 1538 (0.01 m, -10 m).
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        assert!(feed(&mut t, MET_FIRST, t0).is_none());
        let e = feed(&mut t, MET_SECOND, t0).expect("weather");
        let d = &e["data"];
        assert_eq!((&d["dac"], &d["fid"]), (&json!(1), &json!(31)));
        let met = &d["met"];
        assert_eq!(met["lat"], 54.41118);
        assert_eq!(met["lon"], 18.77667);
        assert_eq!(met["time"], "day 20 18:28 UTC");
        assert_eq!(met["wind_kmh"], 31.48);
        assert_eq!(met["wind_dir_deg"], 132);
        assert_eq!(met["temperature_c"], 1.4);
        assert_eq!(met["dew_point_c"], -0.1);
        assert_eq!(met["pressure_hpa"], 1013);
        assert_eq!(met["water_level_m"], 5.38);
        assert_eq!(met["water_temp_c"], -0.1);
        assert_eq!(met["wave_height_m"], 0);
        for absent in [
            "gust_kmh",
            "humidity_pct",
            "visibility_km",
            "swell_height_m",
            "sea_state_bf",
            "precipitation",
        ] {
            assert!(met.get(absent).is_none(), "{absent}");
        }
    }

    #[test]
    fn superseded_weather_layout() {
        // gpsd: lat 3879000, lon 1464000, 11/12 kn, airtemp 473, pressure 232, rising.
        let mut t = Tracker::new(INTERVAL);
        let e = feed(
            &mut t,
            "!AIVDM,1,1,,A,8@2<HW@0BkdhF0dcH59=RiRRDqnJ7wfRwwwwwwwwwwwwwwwwwwwwwwwwwt0,2*7D",
            Instant::now(),
        )
        .expect("weather");
        let met = &e["data"]["met"];
        assert_eq!((&met["lat"], &met["lon"]), (&json!(64.65), &json!(24.4)));
        assert_eq!(
            (&met["wind_kmh"], &met["gust_kmh"]),
            (&json!(20.37), &json!(22.22))
        );
        assert_eq!(met["temperature_c"], -12.7);
        assert_eq!(met["pressure_hpa"], 1032);
        assert_eq!(met["pressure_trend"], "increasing");
        assert!(met.get("dew_point_c").is_none() && met.get("visibility_km").is_none());
    }

    #[test]
    fn signal_level_and_new_position_fields() {
        let mut t = Tracker::new(INTERVAL);
        let line = format!(
            "{} ( MSG: 1, REPEAT: 0, MMSI: 244670316, signalpower: -23.45, ppm: 1.25)",
            position_report(244_670_316, 52.0, 4.0, 100, 900)
        );
        let e = feed(&mut t, &line, Instant::now()).expect("report");
        assert_eq!(e["data"]["signal_db"], -23.5);
        assert_eq!(e["data"]["ppm"], 1.3);
        assert_eq!(e["data"]["accuracy_high"], true);
        assert_eq!(e["data"]["raim"], false);
        assert!(e["data"].get("maneuver").is_none());
    }

    #[test]
    fn memory_is_capped() {
        let mut t = Tracker::new(INTERVAL);
        let t0 = Instant::now();
        let cap = u32::try_from(MAX_VESSELS).expect("small");
        for n in 0..cap + 5 {
            let line = position_report(200_000_000 + n, 50.0, 8.0, 0, 0);
            feed(&mut t, &line, t0 + Duration::from_millis(u64::from(n)));
        }
        assert!(t.len() <= MAX_VESSELS);
        // The oldest were dropped.
        assert!(!t.vessels.contains_key(&200_000_000));
    }
}
