//! AIS sentences (NMEA 0183 `!AIVDM`) and the message types a map needs (ITU-R M.1371-5).
//!
//! AIS-catcher prints one `!AIVDM,<count>,<number>,<seq>,<channel>,<payload>,<fill>*<checksum>`
//! line per received message (several lines for long ones). [`parse_sentence`] checks and splits
//! a line, [`Fragments`] joins the parts of a multi-sentence message, and [`decode`] turns the
//! 6-bit armoured payload into a [`Message`]. Decoded: position reports of class A (1, 2, 3), class B (18, 19) and long range (27)
//! transponders, base stations (4, 11), search-and-rescue aircraft (9), aids to navigation (21)
//! the static data of ships (5, 24), binary messages (6, 8; [`super::binary`] knows some of
//! their payloads, the rest stay raw) and safety related text (12, 14).

use std::collections::HashMap;

use super::binary::{self, Application};

/// Kind of station behind an MMSI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Class {
    /// Class A transponder (SOLAS ships).
    #[default]
    A,
    /// Class B transponder (small craft).
    B,
    /// Shore base station.
    Base,
    /// Aid to navigation (buoy, light, beacon).
    Aton,
    /// Search-and-rescue aircraft.
    Sar,
}

impl Class {
    /// Short code used in events.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::Base => "base",
            Self::Aton => "aton",
            Self::Sar => "sar",
        }
    }
}

/// What one AIS message tells about a station; `None` means "not in this message" or "not
/// available" (the AIS "not available" values are mapped to `None`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    pub msg_type: u8,
    pub mmsi: u32,
    pub class: Class,
    /// Navigational status (0 to 15).
    pub status: Option<u8>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Speed over ground, knots.
    pub sog_kn: Option<f64>,
    /// Course over ground, degrees.
    pub cog_deg: Option<f64>,
    /// True heading, degrees.
    pub heading_deg: Option<u16>,
    /// Altitude of a search-and-rescue aircraft, metres.
    pub altitude_m: Option<u16>,
    pub name: Option<String>,
    pub callsign: Option<String>,
    pub imo: Option<u32>,
    /// Ship and cargo type (20 to 99), or the aid-to-navigation type for `Class::Aton`.
    pub ship_type: Option<u8>,
    pub destination: Option<String>,
    /// `MM-DD HH:MM` (UTC) as reported; an hour or minute that is "not available" is left out.
    pub eta: Option<String>,
    pub draught_m: Option<f64>,
    pub length_m: Option<u16>,
    pub beam_m: Option<u16>,
    /// Distances from the position reference point to the bow, stern, port and starboard side,
    /// metres (AIS dimensions A, B, C and D). `None` when the station sends none of them.
    pub dims: Option<Dims>,
    /// MMSI of the mother ship of an auxiliary craft (98xxxxxxx), from its static data.
    pub mothership_mmsi: Option<u32>,
    /// Rate of turn, degrees per minute (positive to starboard), from class A position reports.
    pub rot_deg_min: Option<f64>,
    /// Position accuracy flag: true = better than 10 m.
    pub accuracy: Option<bool>,
    /// The position is checked by receiver autonomous integrity monitoring.
    pub raim: Option<bool>,
    /// Type of the position fixing device (EPFD), 1 to 15.
    pub epfd: Option<u8>,
    /// AIS version indicator of the static data (0 = ITU-R M.1371-1, 1 and 2 newer editions).
    pub ais_version: Option<u8>,
    /// Special manoeuvre indicator: true = engaged, false = not engaged.
    pub maneuver: Option<bool>,
    /// UTC of a base station report, `YYYY-MM-DD HH:MM:SS`.
    pub utc: Option<String>,
    /// An aid to navigation that does not physically exist.
    pub virtual_aton: Option<bool>,
    /// A floating aid to navigation that is away from its charted place.
    pub off_position: Option<bool>,
    /// Content of a binary or safety related message.
    pub extra: Option<Extra>,
}

/// The content of the message types that carry text or application data.
#[derive(Debug, Clone, PartialEq)]
pub enum Extra {
    /// Safety related text, addressed (12) or broadcast (14, no destination).
    Safety { dest: Option<u32>, text: String },
    /// A binary message, addressed (6) or broadcast (8).
    Binary {
        dest: Option<u32>,
        dac: u16,
        fid: u8,
        /// The application data as hex, and how many bits it has.
        data: String,
        bits: usize,
        app: Option<Application>,
    },
}

/// The four reference-point distances of the ship's dimensions, metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dims {
    pub bow: u16,
    pub stern: u16,
    pub port: u16,
    pub starboard: u16,
}

/// One checked `!AIVDM` sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    pub count: u8,
    pub number: u8,
    /// Sequence id joining the parts of a message (may be empty).
    pub seq: String,
    pub channel: String,
    pub payload: String,
    pub fill: u8,
}

/// Parse one line of AIS-catcher's NMEA output. `None` for anything else (banner lines,
/// statistics, sentences with a wrong checksum or malformed fields).
#[must_use]
pub fn parse_sentence(line: &str) -> Option<Sentence> {
    let line = line.trim();
    let body = line.strip_prefix('!')?;
    let (body, checksum) = body.rsplit_once('*')?;
    let expected = u8::from_str_radix(checksum.get(..2)?, 16).ok()?;
    if body.bytes().fold(0u8, |acc, b| acc ^ b) != expected {
        return None;
    }
    let mut fields = body.split(',');
    let talker = fields.next()?;
    // `VDM`: received from other stations (`VDO` would be the own ship, which a receiver has not).
    if !(talker.len() == 5 && talker.ends_with("VDM")) {
        return None;
    }
    let count = fields.next()?.parse::<u8>().ok()?;
    let number = fields.next()?.parse::<u8>().ok()?;
    let seq = fields.next()?.to_owned();
    let channel = fields.next()?.to_owned();
    let payload = fields.next()?.to_owned();
    let fill = fields.next()?.parse::<u8>().ok()?;
    if count == 0 || number == 0 || number > count || fill > 5 || payload.is_empty() {
        return None;
    }
    Some(Sentence {
        count,
        number,
        seq,
        channel,
        payload,
        fill,
    })
}

/// Collects the parts of multi-sentence messages (a ship's static data takes two).
#[derive(Debug, Default)]
pub struct Fragments {
    pending: HashMap<(String, String), Pending>,
}

#[derive(Debug)]
struct Pending {
    count: u8,
    next: u8,
    payload: String,
}

/// Parts of different messages waiting for their rest; the oldest are dropped beyond this.
const MAX_PENDING: usize = 16;

impl Fragments {
    /// Feed a sentence; returns the complete payload (with its fill bits) once all parts are in.
    pub fn push(&mut self, sentence: Sentence) -> Option<(String, u8)> {
        if sentence.count == 1 {
            return Some((sentence.payload, sentence.fill));
        }
        let key = (sentence.seq, sentence.channel);
        if sentence.number == 1 {
            if self.pending.len() >= MAX_PENDING {
                self.pending.clear();
            }
            self.pending.insert(
                key,
                Pending {
                    count: sentence.count,
                    next: 2,
                    payload: sentence.payload,
                },
            );
            return None;
        }
        let entry = self.pending.get_mut(&key)?;
        if entry.count != sentence.count || entry.next != sentence.number {
            self.pending.remove(&key);
            return None;
        }
        entry.payload.push_str(&sentence.payload);
        entry.next += 1;
        if sentence.number == sentence.count {
            let done = self.pending.remove(&key)?;
            return Some((done.payload, sentence.fill));
        }
        None
    }
}

/// The payload as a bit string.
pub struct Bits {
    bits: Vec<u8>,
}

impl Bits {
    fn from_payload(payload: &str, fill: u8) -> Option<Self> {
        let mut bits = Vec::with_capacity(payload.len() * 6);
        for c in payload.bytes() {
            let mut v = c.checked_sub(48)?;
            if v > 40 {
                v = v.checked_sub(8)?;
            }
            if v > 63 {
                return None;
            }
            for shift in (0..6).rev() {
                bits.push((v >> shift) & 1);
            }
        }
        let keep = bits.len().checked_sub(usize::from(fill))?;
        bits.truncate(keep);
        Some(Self { bits })
    }

    pub(super) fn bit_count(&self) -> usize {
        self.bits.len()
    }

    /// Unsigned field `[start, start + len)`; a field that reaches past the end is `None`.
    pub fn u(&self, start: usize, len: usize) -> Option<u64> {
        let slice = self.bits.get(start..start.checked_add(len)?)?;
        Some(slice.iter().fold(0u64, |acc, b| (acc << 1) | u64::from(*b)))
    }

    /// Two's complement field.
    pub fn i(&self, start: usize, len: usize) -> Option<i64> {
        let raw = i64::try_from(self.u(start, len)?).ok()?;
        Some(if (raw >> (len - 1)) & 1 == 1 {
            raw - (1i64 << len)
        } else {
            raw
        })
    }

    fn small(&self, start: usize, len: usize) -> Option<u16> {
        self.u(start, len).and_then(|v| u16::try_from(v).ok())
    }

    /// 6-bit text of up to `chars` characters, ending at the first `@` (the terminator and
    /// padding), blanks removed; `None` when nothing is left. A field cut short by the end of the message reads as far as it goes.
    pub fn text(&self, start: usize, chars: usize) -> Option<String> {
        let mut out = String::new();
        for n in 0..chars {
            let Some(v) = self.u(start + n * 6, 6) else {
                break;
            };
            let v = u8::try_from(v).ok()?;
            out.push(char::from(if v < 32 { v + 64 } else { v }));
        }
        let trimmed = out.split('@').next().unwrap_or_default().trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    fn flag(&self, at: usize) -> Option<bool> {
        self.u(at, 1).map(|v| v == 1)
    }

    /// Everything from `start` on as hex, the last digit padded with zeros.
    fn hex(&self, start: usize) -> String {
        self.bits
            .get(start..)
            .unwrap_or_default()
            .chunks(4)
            .map(|c| {
                let v = c.iter().fold(0, |a, b| (a << 1) | u32::from(*b)) << (4 - c.len());
                char::from_digit(v, 16).unwrap_or('0')
            })
            .collect()
    }
}

/// Degrees from `raw` units; `None` for the "not available" value or out of range.
fn coordinate(raw: Option<i64>, unavailable: i64, per_degree: f64, limit: f64) -> Option<f64> {
    let raw = raw?;
    if raw == unavailable {
        return None;
    }
    let degrees = raw as f64 / per_degree;
    (degrees.abs() <= limit).then_some((degrees * 1e5).round() / 1e5)
}

/// Longitude and latitude in the 1/10000 minute encoding; both or neither.
fn position(bits: &Bits, lon_at: usize, lat_at: usize) -> (Option<f64>, Option<f64>) {
    let lon = coordinate(bits.i(lon_at, 28), 181 * 600_000, 600_000.0, 180.0);
    let lat = coordinate(bits.i(lat_at, 27), 91 * 600_000, 600_000.0, 90.0);
    if lon.is_some() && lat.is_some() {
        (lon, lat)
    } else {
        (None, None)
    }
}

fn tenths(raw: Option<u64>, unavailable: u64) -> Option<f64> {
    raw.filter(|v| *v != unavailable).map(|v| v as f64 / 10.0)
}

/// The four reference-point distances at `start` (A and B 9 bits, C and D 6 bits); `None` when
/// the station sends none (all zero) or the message is cut short.
fn dimensions(bits: &Bits, start: usize) -> Option<Dims> {
    let d = Dims {
        bow: bits.small(start, 9)?,
        stern: bits.small(start + 9, 9)?,
        port: bits.small(start + 18, 6)?,
        starboard: bits.small(start + 24, 6)?,
    };
    (d.bow + d.stern + d.port + d.starboard > 0).then_some(d)
}

impl Message {
    /// Length, beam and the reference point from the dimensions at `start`.
    fn set_dimensions(&mut self, bits: &Bits, start: usize) {
        self.dims = dimensions(bits, start);
        if let Some(d) = self.dims {
            self.length_m = Some(d.bow + d.stern).filter(|v| *v > 0);
            self.beam_m = Some(d.port + d.starboard).filter(|v| *v > 0);
        }
    }
}

/// Degrees per minute from the transmitted ROT_AIS value (ITU-R M.1371-5, 3.1.1): `-128` is "no
/// turn information", `+-127` is "turning at more than 5 degrees per 30 s" (reported as the
/// formula's 720 degrees per minute, a lower bound), anything else is `(ROT_AIS / 4.733)^2`.
fn rate_of_turn(raw: Option<i64>) -> Option<f64> {
    let raw = raw.filter(|v| *v != -128)?;
    let magnitude = (raw.abs() as f64 / 4.733).powi(2);
    let signed = if raw < 0 { -magnitude } else { magnitude };
    Some((signed * 10.0).round() / 10.0)
}

fn ship_type(raw: Option<u16>) -> Option<u8> {
    raw.and_then(|v| u8::try_from(v).ok()).filter(|v| *v != 0)
}

fn heading(raw: Option<u16>) -> Option<u16> {
    raw.filter(|v| *v < 360)
}

fn eta(bits: &Bits, start: usize) -> Option<String> {
    let month = bits.u(start, 4)?;
    let day = bits.u(start + 4, 5)?;
    let hour = bits.u(start + 9, 5)?;
    let minute = bits.u(start + 14, 6)?;
    if month == 0 || day == 0 {
        return None;
    }
    let mut out = format!("{month:02}-{day:02}");
    if hour < 24 && minute < 60 {
        out.push_str(&format!(" {hour:02}:{minute:02}"));
    }
    Some(out)
}

fn epfd(raw: Option<u64>) -> Option<u8> {
    // 0 is "undefined", 9 to 14 are reserved.
    raw.and_then(|v| u8::try_from(v).ok())
        .filter(|v| (1..=8).contains(v) || *v == 15)
}

/// The UTC of a base station report; year, month, day, hour, minute and second follow each other.
fn utc(bits: &Bits) -> Option<String> {
    let year = bits.u(38, 14)?;
    let month = bits.u(52, 4)?;
    let day = bits.u(56, 5)?;
    let (hour, minute, second) = (bits.u(61, 5)?, bits.u(66, 6)?, bits.u(72, 6)?);
    let valid = (1..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60;
    valid.then(|| format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"))
}

fn destination_mmsi(bits: &Bits) -> Option<u32> {
    bits.u(40, 30)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v != 0)
}

/// Types 6 and 8: the designated area code and function id start at `at`.
fn binary_message(bits: &Bits, msg_type: u8, at: usize, dest: Option<u32>) -> Option<Extra> {
    let dac = bits.small(at, 10)?;
    let fid = u8::try_from(bits.u(at + 10, 6)?).ok()?;
    let start = at + 16;
    Some(Extra::Binary {
        dest,
        dac,
        fid,
        data: bits.hex(start),
        bits: bits.bit_count().saturating_sub(start),
        app: binary::decode(bits, msg_type, start, dac, fid),
    })
}

/// Types 12 and 14: six-bit text from `start` to the end.
fn safety_text(bits: &Bits, start: usize, dest: Option<u32>) -> Option<Extra> {
    let chars = bits.bit_count().checked_sub(start)? / 6;
    let text = bits.text(start, chars)?;
    Some(Extra::Safety { dest, text })
}

/// Decode a complete payload. `None` for message types the plugin does not use, truncated
/// messages and an MMSI of zero.
#[must_use]
pub fn decode(payload: &str, fill: u8) -> Option<Message> {
    let bits = Bits::from_payload(payload, fill)?;
    let msg_type = u8::try_from(bits.u(0, 6)?).ok()?;
    let mmsi = u32::try_from(bits.u(8, 30)?).ok().filter(|m| *m != 0)?;
    let mut m = Message {
        msg_type,
        mmsi,
        ..Message::default()
    };
    match msg_type {
        1..=3 => {
            if bits.bit_count() < 137 {
                return None;
            }
            m.status = bits.small(38, 4).and_then(|v| u8::try_from(v).ok());
            m.rot_deg_min = rate_of_turn(bits.i(42, 8));
            m.sog_kn = tenths(bits.u(50, 10), 1023);
            (m.lon, m.lat) = position(&bits, 61, 89);
            m.cog_deg = tenths(bits.u(116, 12), 3600);
            m.heading_deg = heading(bits.small(128, 9));
            m.accuracy = bits.flag(60);
            m.maneuver = match bits.u(143, 2) {
                Some(1) => Some(false),
                Some(2) => Some(true),
                _ => None,
            };
            m.raim = bits.flag(148);
        }
        // 11 is the UTC response of a mobile station: its position, but not what it is.
        4 | 11 => {
            if bits.bit_count() < 134 {
                return None;
            }
            if msg_type == 4 {
                m.class = Class::Base;
                m.utc = utc(&bits);
                m.epfd = epfd(bits.u(134, 4));
            }
            (m.lon, m.lat) = position(&bits, 79, 107);
            m.accuracy = bits.flag(78);
            m.raim = bits.flag(148);
        }
        5 => {
            if bits.bit_count() < 420 {
                return None;
            }
            m.imo = bits
                .u(40, 30)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v != 0);
            m.callsign = bits.text(70, 7);
            m.name = bits.text(112, 20);
            m.ship_type = ship_type(bits.small(232, 8));
            m.set_dimensions(&bits, 240);
            m.eta = eta(&bits, 274);
            m.draught_m = tenths(bits.u(294, 8), 0);
            m.destination = bits.text(302, 20);
            m.ais_version = bits.small(38, 2).and_then(|v| u8::try_from(v).ok());
            m.epfd = epfd(bits.u(270, 4));
        }
        9 => {
            if bits.bit_count() < 133 {
                return None;
            }
            m.class = Class::Sar;
            m.altitude_m = bits.small(38, 12).filter(|v| *v != 4095);
            m.sog_kn = bits.u(50, 10).filter(|v| *v != 1023).map(|v| v as f64);
            (m.lon, m.lat) = position(&bits, 61, 89);
            m.cog_deg = tenths(bits.u(116, 12), 3600);
            m.accuracy = bits.flag(60);
            m.raim = bits.flag(147);
        }
        18 | 19 => {
            if bits.bit_count() < 133 {
                return None;
            }
            m.class = Class::B;
            m.sog_kn = tenths(bits.u(46, 10), 1023);
            (m.lon, m.lat) = position(&bits, 57, 85);
            m.cog_deg = tenths(bits.u(112, 12), 3600);
            m.heading_deg = heading(bits.small(124, 9));
            m.accuracy = bits.flag(56);
            m.raim = bits.flag(if msg_type == 18 { 147 } else { 305 });
            if msg_type == 19 && bits.bit_count() >= 305 {
                m.epfd = epfd(bits.u(301, 4));
            }
            if msg_type == 19 && bits.bit_count() >= 300 {
                m.name = bits.text(143, 20);
                m.ship_type = ship_type(bits.small(263, 8));
                m.set_dimensions(&bits, 271);
            }
        }
        21 => {
            if bits.bit_count() < 272 {
                return None;
            }
            m.class = Class::Aton;
            m.ship_type = bits.small(38, 5).and_then(|v| u8::try_from(v).ok());
            m.name = bits.text(43, 20);
            (m.lon, m.lat) = position(&bits, 164, 192);
            m.set_dimensions(&bits, 219);
            m.accuracy = bits.flag(163);
            m.epfd = epfd(bits.u(249, 4));
            // The off position flag is only valid for floating aids with a time stamp.
            m.off_position = bits
                .u(253, 6)
                .filter(|second| *second < 60)
                .and_then(|_| bits.flag(259));
            m.raim = bits.flag(268);
            m.virtual_aton = bits.flag(269);
            // A name longer than 20 characters continues after the fixed part.
            if bits.bit_count() > 272
                && let Some(name) = m.name.as_mut()
                && name.chars().count() == 20
                && let Some(more) = bits.text(272, (bits.bit_count() - 272) / 6)
            {
                name.push_str(&more);
            }
        }
        24 => {
            m.class = Class::B;
            match bits.u(38, 2)? {
                0 => {
                    if bits.bit_count() < 160 {
                        return None;
                    }
                    m.name = bits.text(40, 20);
                }
                1 => {
                    if bits.bit_count() < 162 {
                        return None;
                    }
                    m.ship_type = ship_type(bits.small(40, 8));
                    m.callsign = bits.text(90, 7);
                    // For an auxiliary craft these 30 bits are the mother ship, not a size.
                    if mmsi / 10_000_000 == 98 {
                        m.mothership_mmsi = bits
                            .u(132, 30)
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| *v != 0);
                    } else {
                        m.set_dimensions(&bits, 132);
                    }
                }
                _ => return None,
            }
        }
        27 => {
            if bits.bit_count() < 94 {
                return None;
            }
            m.status = bits.small(40, 4).and_then(|v| u8::try_from(v).ok());
            // 1/10 minute units in 18 and 17 bits.
            let lon = coordinate(bits.i(44, 18), 181 * 600, 600.0, 180.0);
            let lat = coordinate(bits.i(62, 17), 91 * 600, 600.0, 90.0);
            if let (Some(lon), Some(lat)) = (lon, lat) {
                m.lon = Some(lon);
                m.lat = Some(lat);
            }
            m.sog_kn = bits.u(79, 6).filter(|v| *v != 63).map(|v| v as f64);
            m.cog_deg = bits.u(85, 9).filter(|v| *v != 511).map(|v| v as f64);
            m.accuracy = bits.flag(38);
            m.raim = bits.flag(39);
        }
        6 => m.extra = Some(binary_message(&bits, 6, 72, destination_mmsi(&bits))?),
        8 => m.extra = Some(binary_message(&bits, 8, 40, None)?),
        12 => m.extra = Some(safety_text(&bits, 72, destination_mmsi(&bits))?),
        14 => m.extra = Some(safety_text(&bits, 40, None)?),
        _ => return None,
    }
    Some(m)
}

/// Human text of a navigational status.
#[must_use]
pub fn status_text(status: u8) -> &'static str {
    match status {
        0 => "Under way using engine",
        1 => "At anchor",
        2 => "Not under command",
        3 => "Restricted manoeuvrability",
        4 => "Constrained by her draught",
        5 => "Moored",
        6 => "Aground",
        7 => "Engaged in fishing",
        8 => "Under way sailing",
        11 => "Towing astern",
        12 => "Pushing ahead or towing alongside",
        14 => "AIS-SART / MOB / EPIRB active",
        15 => "Not defined",
        _ => "Reserved",
    }
}

/// Human text of a ship and cargo type (20 to 99).
#[must_use]
pub fn ship_type_text(code: u8) -> &'static str {
    match code {
        20..=29 => "Wing in ground",
        30 => "Fishing",
        31 => "Towing",
        32 => "Towing (large)",
        33 => "Dredging or underwater operations",
        34 => "Diving operations",
        35 => "Military operations",
        36 => "Sailing",
        37 => "Pleasure craft",
        40..=49 => "High-speed craft",
        50 => "Pilot vessel",
        51 => "Search and rescue vessel",
        52 => "Tug",
        53 => "Port tender",
        54 => "Anti-pollution vessel",
        55 => "Law enforcement",
        58 => "Medical transport",
        59 => "Non-combatant ship",
        60..=69 => "Passenger",
        70..=79 => "Cargo",
        80..=89 => "Tanker",
        _ => "Other",
    }
}

/// Human text of the type of position fixing device (EPFD).
#[must_use]
pub fn epfd_text(code: u8) -> &'static str {
    match code {
        1 => "GPS",
        2 => "GLONASS",
        3 => "GPS and GLONASS",
        4 => "Loran-C",
        5 => "Chayka",
        6 => "Integrated navigation system",
        7 => "Surveyed",
        8 => "Galileo",
        15 => "Internal GNSS",
        _ => "Undefined",
    }
}

/// Human text of an aid-to-navigation type (message 21).
#[must_use]
pub fn aton_type_text(code: u8) -> &'static str {
    match code {
        1 => "Reference point",
        2 => "RACON",
        3 => "Fixed structure off shore",
        5 => "Light without sectors",
        6 => "Light with sectors",
        7 => "Leading light front",
        8 => "Leading light rear",
        9 | 21 => "Cardinal mark north",
        10 | 22 => "Cardinal mark east",
        11 | 23 => "Cardinal mark south",
        12 | 24 => "Cardinal mark west",
        13 | 25 => "Port hand mark",
        14 | 26 => "Starboard hand mark",
        15 | 27 => "Preferred channel port hand",
        16 | 28 => "Preferred channel starboard hand",
        17 | 29 => "Isolated danger",
        18 | 30 => "Safe water",
        19 | 31 => "Special mark",
        20 => "Light vessel / LANBY / rig",
        _ => "Aid to navigation",
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Builds AIS sentences from fields, for the tests of this and the tracker.

    /// Append `value` as a `len`-bit field.
    pub fn push(bits: &mut Vec<u8>, value: u64, len: usize) {
        for shift in (0..len).rev() {
            // Fields wider than the value are zero padded.
            bits.push(u8::from(shift < 64 && (value >> shift) & 1 == 1));
        }
    }

    pub fn push_signed(bits: &mut Vec<u8>, value: i64, len: usize) {
        let mask = (1u64 << len) - 1;
        push(bits, (value as u64) & mask, len);
    }

    /// `chars` 6-bit characters of `text` (upper case ASCII), padded with `@`.
    pub fn push_text(bits: &mut Vec<u8>, text: &str, chars: usize) {
        let mut bytes: Vec<u8> = text.bytes().collect();
        bytes.resize(chars, b'@');
        for b in bytes {
            push(bits, u64::from(if b >= 64 { b - 64 } else { b }), 6);
        }
    }

    /// Armour `bits` and wrap them in sentence(s) of at most `per` payload characters.
    pub fn sentences(bits: &[u8], seq: &str, per: usize) -> Vec<String> {
        let fill = (6 - bits.len() % 6) % 6;
        let mut padded = bits.to_vec();
        padded.extend(std::iter::repeat_n(0, fill));
        let chars: String = padded
            .chunks(6)
            .map(|c| {
                let v = c.iter().fold(0u8, |a, b| (a << 1) | b);
                char::from(if v < 40 { v + 48 } else { v + 56 })
            })
            .collect();
        let parts: Vec<&str> = chars
            .as_bytes()
            .chunks(per)
            .map(|c| std::str::from_utf8(c).unwrap_or(""))
            .collect();
        let count = parts.len();
        parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let fill = if i + 1 == count { fill } else { 0 };
                let seq = if count > 1 { seq } else { "" };
                let body = format!("AIVDM,{count},{},{seq},A,{part},{fill}", i + 1);
                let sum = body.bytes().fold(0u8, |a, b| a ^ b);
                format!("!{body}*{sum:02X}")
            })
            .collect()
    }

    /// A class A position report of `mmsi` at `lat`/`lon`.
    pub fn position_report(
        mmsi: u32,
        lat: f64,
        lon: f64,
        sog_tenths: u64,
        cog_tenths: u64,
    ) -> String {
        let mut b = Vec::new();
        push(&mut b, 1, 6);
        push(&mut b, 0, 2);
        push(&mut b, u64::from(mmsi), 30);
        push(&mut b, 0, 4);
        push_signed(&mut b, 0, 8);
        push(&mut b, sog_tenths, 10);
        push(&mut b, 1, 1);
        push_signed(&mut b, (lon * 600_000.0).round() as i64, 28);
        push_signed(&mut b, (lat * 600_000.0).round() as i64, 27);
        push(&mut b, cog_tenths, 12);
        push(&mut b, 511, 9);
        push(&mut b, 30, 6);
        push(&mut b, 0, 25);
        sentences(&b, "", 60).remove(0)
    }

    /// A type 24 part B (class B static data) with `dims` in the dimension bits.
    pub fn class_b_static(mmsi: u32, dims: u64) -> String {
        let mut b = Vec::new();
        push(&mut b, 24, 6);
        push(&mut b, 0, 2);
        push(&mut b, u64::from(mmsi), 30);
        push(&mut b, 1, 2);
        push(&mut b, 36, 8);
        push_text(&mut b, "", 7);
        push_text(&mut b, "DD1234", 7);
        push(&mut b, dims, 30);
        push(&mut b, 0, 6);
        sentences(&b, "", 60).remove(0)
    }

    /// A type 4 (base station) or 11 (UTC response of a mobile) report.
    pub fn utc_report(msg_type: u64, mmsi: u32, lat: f64, lon: f64) -> String {
        let mut b = Vec::new();
        push(&mut b, msg_type, 6);
        push(&mut b, 0, 2);
        push(&mut b, u64::from(mmsi), 30);
        push(&mut b, 0, 40);
        push(&mut b, 0, 1);
        push_signed(&mut b, (lon * 600_000.0).round() as i64, 28);
        push_signed(&mut b, (lat * 600_000.0).round() as i64, 27);
        push(&mut b, 0, 34);
        sentences(&b, "", 60).remove(0)
    }

    /// The two sentences of a type 5 message.
    pub fn static_report(mmsi: u32, name: &str, destination: &str) -> Vec<String> {
        let mut b = Vec::new();
        push(&mut b, 5, 6);
        push(&mut b, 0, 2);
        push(&mut b, u64::from(mmsi), 30);
        push(&mut b, 0, 2);
        push(&mut b, 9_321_483, 30);
        push_text(&mut b, "PH1234", 7);
        push_text(&mut b, name, 20);
        push(&mut b, 70, 8);
        push(&mut b, 300, 9);
        push(&mut b, 100, 9);
        push(&mut b, 20, 6);
        push(&mut b, 38, 6);
        push(&mut b, 1, 4);
        push(&mut b, 11, 4);
        push(&mut b, 24, 5);
        push(&mut b, 18, 5);
        push(&mut b, 30, 6);
        push(&mut b, 145, 8);
        push_text(&mut b, destination, 20);
        push(&mut b, 0, 2);
        sentences(&b, "3", 40)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use serde_json::{Value, json};

    /// A class A position report as gpsd documents it (MMSI 477553000, moored in Seattle).
    const GPSD: &str = "!AIVDM,1,1,,B,177KQJ5000G?tO`K>RA1wUbN0TKH,0*5C";

    fn decode_one(line: &str) -> Option<Message> {
        let s = parse_sentence(line)?;
        decode(&s.payload, s.fill)
    }

    #[test]
    fn gpsd_position_report() {
        let m = decode_one(GPSD).expect("message");
        assert_eq!((m.msg_type, m.mmsi, m.class), (1, 477_553_000, Class::A));
        assert_eq!(m.status, Some(5));
        assert_eq!(m.sog_kn, Some(0.0));
        assert_eq!(m.cog_deg, Some(51.0));
        assert_eq!(m.heading_deg, Some(181));
        let (lat, lon) = (m.lat.expect("lat"), m.lon.expect("lon"));
        assert!((lat - 47.58283).abs() < 1e-4, "{lat}");
        assert!((lon + 122.34583).abs() < 1e-4, "{lon}");
    }

    #[test]
    fn bad_checksum_and_foreign_sentences_are_ignored() {
        assert!(parse_sentence(&GPSD.replace("*5C", "*5D")).is_none());
        assert!(parse_sentence("$GPGGA,1,2,3*00").is_none());
        assert!(parse_sentence("AIS-catcher (build 123)").is_none());
        assert!(parse_sentence("!AIVDM,1,1,,B,,0*00").is_none());
    }

    #[test]
    fn class_a_report_round_trip() {
        let line = position_report(211_234_560, 54.25, -5.5, 123, 2704);
        let m = decode_one(&line).expect("message");
        assert_eq!(m.mmsi, 211_234_560);
        assert_eq!(m.sog_kn, Some(12.3));
        assert_eq!(m.cog_deg, Some(270.4));
        assert_eq!(m.heading_deg, None);
        assert_eq!((m.lat, m.lon), (Some(54.25), Some(-5.5)));
    }

    #[test]
    fn unavailable_position_and_speed_are_none() {
        let mut b = Vec::new();
        push(&mut b, 1, 6);
        push(&mut b, 0, 2);
        push(&mut b, 244_000_001, 30);
        push(&mut b, 15, 4);
        push_signed(&mut b, 0, 8);
        push(&mut b, 1023, 10);
        push(&mut b, 0, 1);
        push_signed(&mut b, 108_600_000, 28);
        push_signed(&mut b, 54_600_000, 27);
        push(&mut b, 3600, 12);
        push(&mut b, 511, 9);
        push(&mut b, 60, 6);
        push(&mut b, 0, 25);
        let m = decode_one(&sentences(&b, "", 60)[0]).expect("message");
        assert_eq!(
            (m.lat, m.lon, m.sog_kn, m.cog_deg),
            (None, None, None, None)
        );
    }

    #[test]
    fn static_data_comes_in_two_sentences() {
        let lines = static_report(244_670_316, "EVER GIVEN", "NLRTM");
        assert_eq!(lines.len(), 2);
        let mut frags = Fragments::default();
        assert!(
            frags
                .push(parse_sentence(&lines[0]).expect("first"))
                .is_none()
        );
        let (payload, fill) = frags
            .push(parse_sentence(&lines[1]).expect("second"))
            .expect("done");
        let m = decode(&payload, fill).expect("message");
        assert_eq!(m.name.as_deref(), Some("EVER GIVEN"));
        assert_eq!(m.callsign.as_deref(), Some("PH1234"));
        assert_eq!(m.imo, Some(9_321_483));
        assert_eq!(m.ship_type, Some(70));
        assert_eq!((m.length_m, m.beam_m), (Some(400), Some(58)));
        assert_eq!(
            m.dims,
            Some(Dims {
                bow: 300,
                stern: 100,
                port: 20,
                starboard: 38
            })
        );
        assert_eq!(m.destination.as_deref(), Some("NLRTM"));
        assert_eq!(m.eta.as_deref(), Some("11-24 18:30"));
        assert_eq!(m.draught_m, Some(14.5));
    }

    #[test]
    fn rate_of_turn_follows_the_itu_formula() {
        assert_eq!(rate_of_turn(Some(0)), Some(0.0));
        assert_eq!(rate_of_turn(Some(-128)), None);
        assert_eq!(rate_of_turn(None), None);
        // 4.733 * sqrt(1) = 4.733: one degree per minute to starboard, then to port.
        assert_eq!(rate_of_turn(Some(5)), Some(1.1));
        assert_eq!(rate_of_turn(Some(-10)), Some(-4.5));
        // The saturated value is the formula's maximum.
        assert_eq!(rate_of_turn(Some(127)), Some(720.0));
        assert_eq!(rate_of_turn(Some(-127)), Some(-720.0));
    }

    #[test]
    fn position_reports_carry_a_rate_of_turn_of_zero() {
        let m = decode_one(&position_report(244_670_316, 52.0, 4.0, 100, 900)).expect("message");
        assert_eq!(m.rot_deg_min, Some(0.0));
        assert_eq!(m.dims, None);
    }

    #[test]
    fn an_auxiliary_craft_sends_its_mother_ship_instead_of_a_size() {
        let mother = 244_670_316;
        let m = decode_one(&class_b_static(982_440_001, mother)).expect("message");
        assert_eq!(m.mothership_mmsi, Some(244_670_316));
        assert_eq!((m.dims, m.length_m, m.beam_m), (None, None, None));
        // Anybody else's bits are dimensions.
        let m = decode_one(&class_b_static(211_123_456, mother)).expect("message");
        assert_eq!(m.mothership_mmsi, None);
        assert!(m.dims.is_some());
    }

    #[test]
    fn only_type_4_makes_a_base_station() {
        let m = decode_one(&utc_report(4, 2_111_000, 54.0, 8.0)).expect("message");
        assert_eq!(m.class, Class::Base);
        let m = decode_one(&utc_report(11, 211_123_456, 54.0, 8.0)).expect("message");
        assert_eq!(m.class, Class::A);
        assert_eq!(m.lat, Some(54.0));
    }

    #[test]
    fn lost_fragment_does_not_poison_the_next_message() {
        let mut frags = Fragments::default();
        let part = |number: u8, payload: &str| Sentence {
            count: 2,
            number,
            seq: "1".into(),
            channel: "A".into(),
            payload: payload.into(),
            fill: 0,
        };
        assert!(frags.push(part(1, "AAAA")).is_none());
        assert!(frags.push(part(1, "BBBB")).is_none());
        assert_eq!(frags.push(part(2, "CC")), Some(("BBBBCC".into(), 0)));
        assert!(frags.push(part(2, "DD")).is_none());
    }

    #[test]
    fn class_b_aton_and_base_station() {
        let mut b = Vec::new();
        push(&mut b, 18, 6);
        push(&mut b, 0, 2);
        push(&mut b, 338_123_456, 30);
        push(&mut b, 0, 8);
        push(&mut b, 55, 10); // 5.5 kn
        push(&mut b, 1, 1);
        push_signed(&mut b, 10 * 600_000, 28);
        push_signed(&mut b, -33 * 600_000, 27);
        push(&mut b, 900, 12);
        push(&mut b, 90, 9);
        push(&mut b, 5, 6);
        push(&mut b, 0, 30);
        let m = decode_one(&sentences(&b, "", 60)[0]).expect("class B");
        assert_eq!(
            (m.class, m.sog_kn, m.heading_deg),
            (Class::B, Some(5.5), Some(90))
        );
        assert_eq!((m.lat, m.lon), (Some(-33.0), Some(10.0)));

        let mut b = Vec::new();
        push(&mut b, 21, 6);
        push(&mut b, 0, 2);
        push(&mut b, 992_111_000, 30);
        push(&mut b, 14, 5);
        push_text(&mut b, "FAIRWAY 3", 20);
        push(&mut b, 0, 1);
        push_signed(&mut b, 5 * 600_000, 28);
        push_signed(&mut b, 53 * 600_000, 27);
        push(&mut b, 0, 9 + 9 + 6 + 6 + 4 + 6 + 1 + 8 + 4);
        let m = decode_one(&sentences(&b, "", 60)[0]).expect("aton");
        assert_eq!((m.class, m.ship_type), (Class::Aton, Some(14)));
        assert_eq!(m.name.as_deref(), Some("FAIRWAY 3"));
        assert_eq!(aton_type_text(14), "Starboard hand mark");

        let mut b = Vec::new();
        push(&mut b, 4, 6);
        push(&mut b, 0, 2);
        push(&mut b, 2_320_001, 30);
        push(&mut b, 2026, 14);
        push(&mut b, 11, 4);
        push(&mut b, 14, 5);
        push(&mut b, 9, 5);
        push(&mut b, 30, 6);
        push(&mut b, 0, 6);
        push(&mut b, 1, 1);
        push_signed(&mut b, -3 * 600_000, 28);
        push_signed(&mut b, 55 * 600_000, 27);
        push(&mut b, 0, 34);
        let m = decode_one(&sentences(&b, "", 60)[0]).expect("base station");
        assert_eq!(
            (m.class, m.lat, m.lon),
            (Class::Base, Some(55.0), Some(-3.0))
        );
    }

    #[test]
    fn class_b_static_data_has_two_parts() {
        let mut a = Vec::new();
        push(&mut a, 24, 6);
        push(&mut a, 0, 2);
        push(&mut a, 338_123_456, 30);
        push(&mut a, 0, 2);
        push_text(&mut a, "SEA BREEZE", 20);
        let m = decode_one(&sentences(&a, "", 60)[0]).expect("part A");
        assert_eq!((m.class, m.name.as_deref()), (Class::B, Some("SEA BREEZE")));

        let mut b = Vec::new();
        push(&mut b, 24, 6);
        push(&mut b, 0, 2);
        push(&mut b, 338_123_456, 30);
        push(&mut b, 1, 2);
        push(&mut b, 37, 8);
        push_text(&mut b, "ABC", 3); // vendor id, 18 bits
        push(&mut b, 0, 4 + 20); // model and serial
        push_text(&mut b, "DE1234", 7);
        push(&mut b, 10, 9);
        push(&mut b, 2, 9);
        push(&mut b, 1, 6);
        push(&mut b, 2, 6);
        push(&mut b, 0, 6);
        let m = decode_one(&sentences(&b, "", 60)[0]).expect("part B");
        assert_eq!(m.ship_type, Some(37));
        assert_eq!(m.callsign.as_deref(), Some("DE1234"));
        assert_eq!((m.length_m, m.beam_m), (Some(12), Some(3)));
    }

    #[test]
    fn truncated_and_unused_messages_are_dropped() {
        assert!(decode("15", 0).is_none());
        let mut b = Vec::new();
        push(&mut b, 7, 6); // acknowledgement: not used
        push(&mut b, 0, 2);
        push(&mut b, 123_456_789, 30);
        push(&mut b, 0, 40);
        assert!(decode_one(&sentences(&b, "", 60)[0]).is_none());
        let mut b = Vec::new();
        push(&mut b, 1, 6);
        push(&mut b, 0, 2);
        push(&mut b, 0, 30); // MMSI 0
        push(&mut b, 0, 130);
        assert!(decode_one(&sentences(&b, "", 60)[0]).is_none());
    }

    // Sentences from gpsd's test/sample.aivdm (BSD licensed, real traffic); the expected values
    // are gpsd's own decoding (test/sample.aivdm.ju.chk), converted to metric units.

    fn joined(lines: &[&str]) -> Message {
        let mut fragments = Fragments::default();
        for line in lines {
            let s = parse_sentence(line).expect("sentence");
            if let Some((payload, fill)) = fragments.push(s) {
                return decode(&payload, fill).expect("message");
            }
        }
        panic!("incomplete");
    }

    fn application(m: &Message) -> &Value {
        match m.extra.as_ref() {
            Some(Extra::Binary { app: Some(app), .. }) => &app.value,
            other => panic!("no application data: {other:?}"),
        }
    }

    #[test]
    fn addressed_safety_text() {
        let m = joined(&[
            "!AIVDM,1,1,,A,<02:oP0kKcv0@<51C5PB5@?BDPD?P:?2?EB7PDB16693P381>>5<PikP,0*37",
        ]);
        assert_eq!((m.msg_type, m.mmsi), (12, 2_275_200));
        assert_eq!(
            m.extra,
            Some(Extra::Safety {
                dest: Some(215_724_000),
                text: "PLEASE REPORT TO JOBOURG TRAFFIC CHANNEL 13".into()
            })
        );
    }

    #[test]
    fn broadcast_safety_text() {
        let m = joined(&["!AIVDM,1,1,,A,>5?Per18=HB1U:1@E=B0m<L,2*51"]);
        assert_eq!((m.msg_type, m.mmsi), (14, 351_809_000));
        assert_eq!(
            m.extra,
            Some(Extra::Safety {
                dest: None,
                text: "RCVD YR TEST MSG".into()
            })
        );
    }

    #[test]
    fn text_ends_at_the_first_terminator() {
        let mut b = Vec::new();
        push(&mut b, 14, 6);
        push(&mut b, 0, 2);
        push(&mut b, 211_000_001, 30);
        push(&mut b, 0, 2);
        push_text(&mut b, "STOP@JUNK", 9);
        let m = decode_one(&sentences(&b, "", 60)[0]).expect("message");
        assert_eq!(
            m.extra,
            Some(Extra::Safety {
                dest: None,
                text: "STOP".into()
            })
        );
    }

    #[test]
    fn persons_on_board() {
        let m = joined(&["!AIVDM,1,1,,B,63KtJ`80b=Ch050M20,4*37"]);
        assert_eq!(m.mmsi, 230_628_000);
        assert_eq!(application(&m), &json!(929));
    }

    #[test]
    fn inland_static_data() {
        let m = joined(&["!AIVDM,1,1,,B,83aDChPj2d<dL<uM=hhhI?a@6HP0,0*40"]);
        assert_eq!(m.mmsi, 244_650_946);
        assert_eq!(
            application(&m),
            &json!({
                "eni": "02103547", "length_m": 39, "beam_m": 5, "draught_m": 2.04,
                "eri_type": 8010, "eri_type_text": "Motor freighter",
                // Load status 1 is "loaded" in EU 2019/838 (gpsd prints "Unloaded").
                "hazard": "No blue cones", "load": "Loaded"
            })
        );
    }

    #[test]
    fn unknown_binary_payload_stays_raw() {
        // DAC 366, FI 56: gpsd shows its 256 data bits as hex.
        let m =
            joined(&["!AIVDM,1,1,,A,85Mwp`1Kf3aCnsNvBWLi=wQuNhA5t43N`5nCuI=p<IBfVqnMgPGs,0*47"]);
        let Some(Extra::Binary { dac, fid, app, .. }) = m.extra else {
            panic!("not binary");
        };
        assert_eq!((dac, fid, app), (366, 56, None));
    }
}
