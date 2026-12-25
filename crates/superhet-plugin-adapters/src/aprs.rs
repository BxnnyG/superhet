//! APRS (AX.25 UI frames, Bell 202 AFSK 1200 baud) through direwolf.
//!
//! direwolf reads raw `s16le` mono audio from stdin (`ADEVICE stdin null`) and prints each
//! received frame in the monitor format of TNC2, preceded by a channel tag:
//!
//! ```text
//! [0.3] N0CALL-9>APRS,WIDE1-1,WIDE2-1:!5230.50N/01324.30E>Superhet APRS test
//! ```
//!
//! Bytes outside printable ASCII are shown as `<0x1c>`. The line is split into source,
//! destination, digipeater path and information field; the information field is decoded after
//! the APRS 1.0.1 protocol reference: plain and compressed positions, objects and items, Mic-E
//! (including its status and altitude), weather, telemetry, PHG and range, messages, status
//! reports, NMEA sentences and third-party frames. Everything else is passed on as
//! `type: "other"` with the raw text, so nothing is lost.

use serde_json::{Map, Value, json};

mod extras;
mod weather;

use crate::event::{MAX_TEXT, event, round5, truncate};

/// The instance has no options; reject any config so typos do not go unnoticed.
///
/// # Errors
/// When `config` is neither `null` nor an empty object.
pub fn check_config(config: &Value) -> Result<(), String> {
    match config {
        Value::Null => Ok(()),
        Value::Object(object) if object.is_empty() => Ok(()),
        _ => Err("this plugin takes no configuration".into()),
    }
}

/// Map one output line of direwolf to an `aprs.packet` event.
#[must_use]
pub fn parse_line(line: &str) -> Option<Value> {
    let line = line.trim_end_matches(['\r', '\n']);
    let rest = line.strip_prefix('[')?;
    let (_, rest) = rest.split_once("] ")?;
    let (header, info_text) = rest.split_once(':')?;
    let (source, tail) = header.split_once('>')?;
    if !is_callsign(source) {
        return None;
    }
    let mut hops = tail.split(',');
    let dest = hops
        .next()
        .filter(|d| is_callsign(d.trim_end_matches('*')))?;
    let path: Vec<&str> = hops.collect();
    if !path.iter().all(|h| is_callsign(h.trim_end_matches('*'))) {
        return None;
    }
    let info = unescape(info_text);

    let mut data = Map::new();
    data.insert("source".into(), json!(source));
    data.insert("dest".into(), json!(dest));
    data.insert("path".into(), json!(path));
    data.insert("info".into(), json!(truncate(info_text, MAX_TEXT)));
    let summary = match info.first() {
        Some(b'}') => third_party(&info[1..], &mut data),
        _ => decode_info(dest, &info, &mut data),
    };
    if data.get("type") != Some(&json!("mic-e"))
        && !data.contains_key("third_party")
        && let Some(device) = extras::tocall_device(dest)
    {
        data.insert("device".into(), json!(device));
    }
    if ["comment", "status", "message"]
        .iter()
        .filter_map(|key| data.get(*key).and_then(Value::as_str))
        .any(|text| text.contains("!EMERGENCY!"))
    {
        data.insert("emergency".into(), json!(true));
    }
    let summary = match summary {
        Some(text) if data.contains_key("emergency") => format!("{source}: EMERGENCY {text}"),
        Some(text) => format!("{source}: {text}"),
        None => format!("{source}: {}", truncate(info_text, 200)),
    };
    data.insert("summary".into(), json!(summary));
    Some(event("aprs.packet", data))
}

/// Callsign with optional SSID: 1-9 alphanumerics, then `-` and 1-2 alphanumerics.
fn is_callsign(text: &str) -> bool {
    let (call, ssid) = match text.split_once('-') {
        Some((call, ssid)) => (call, Some(ssid)),
        None => (text, None),
    };
    let ok = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    ok(call, 9) && ssid.is_none_or(|s| ok(s, 2))
}

/// Undo direwolf's `<0xNN>` escapes.
fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && bytes.get(i + 1) == Some(&b'0')
            && bytes.get(i + 2) == Some(&b'x')
            && bytes.get(i + 5) == Some(&b'>')
            && let Some(hex) = text.get(i + 3..i + 5)
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            i += 6;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn lossy(bytes: &[u8]) -> String {
    truncate(String::from_utf8_lossy(bytes).trim(), MAX_TEXT)
}

/// Decode the information field into `data`; returns the human summary (without the source).
fn decode_info(dest: &str, info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    let dti = *info.first()?;
    match dti {
        b'!' | b'=' => position_report(&info[1..], data),
        b'/' | b'@' => position_report(info.get(8..)?, data),
        b'`' | b'\'' | 0x1c | 0x1d => mic_e(dest, info, data),
        b':' => message(info, data),
        b'>' => status(&info[1..], data),
        b';' => object(info, data),
        b')' => item(info, data),
        b'_' => positionless_weather(info, data),
        b'T' if info.get(1) == Some(&b'#') => {
            data.insert("type".into(), json!("telemetry"));
            let report = extras::telemetry_report(&lossy(&info[2..]))?;
            let values: Vec<String> = report["analog"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| v.as_f64().unwrap_or_default().to_string())
                .collect();
            let summary = format!(
                "telemetry #{} {}",
                report["seq"].as_str().unwrap_or_default(),
                values.join(",")
            );
            data.insert("telemetry".into(), report);
            Some(summary)
        }
        b'$' => nmea(info, data),
        _ => {
            data.insert("type".into(), json!("other"));
            None
        }
    }
}

struct Position {
    lat: f64,
    lon: f64,
    table: char,
    code: char,
    /// Bytes after the position (and symbol).
    rest: usize,
    /// Course/speed extension of a compressed position.
    course_speed: Option<(u16, f64)>,
    /// Altitude in feet or radio range in miles from the compressed `cs` bytes.
    altitude_ft: Option<f64>,
    range_miles: Option<f64>,
    /// Blanked digits (position ambiguity).
    ambiguity: u8,
}

fn put_position(data: &mut Map<String, Value>, pos: &Position, rest: &[u8]) -> String {
    data.insert("lat".into(), json!(round5(pos.lat)));
    data.insert("lon".into(), json!(round5(pos.lon)));
    data.insert("symbol".into(), json!(format!("{}{}", pos.table, pos.code)));
    if pos.ambiguity > 0 {
        data.insert("ambiguity".into(), json!(pos.ambiguity));
    }
    let mut comment = rest;
    let mut altitude_ft = pos.altitude_ft;
    if let Some(miles) = pos.range_miles {
        data.insert("range_km".into(), json!((miles * 16.093_44).round() / 10.0));
    }
    // The weather station symbol turns the course/speed extension into wind and the comment
    // into weather data.
    let mut wx = Map::new();
    if pos.code == '_' {
        let mut wind_given = false;
        if let Some((course, speed_kn)) = pos.course_speed {
            wx.insert("wind_dir_deg".into(), json!(course));
            wx.insert("wind_kmh".into(), json!((speed_kn * 18.52).round() / 10.0));
            wind_given = true;
        } else if weather::wind_extension(comment, &mut wx) {
            comment = &comment[7..];
            wind_given = true;
        }
        let used = weather::fields(comment, wind_given, &mut wx);
        comment = &comment[used..];
    } else {
        // Plain positions carry "ccc/sss" right after the symbol.
        let mut extension = pos.course_speed;
        if extension.is_none()
            && let Some(ext) = comment.get(..7)
            && ext[3] == b'/'
            && ext[..3].iter().chain(&ext[4..]).all(u8::is_ascii_digit)
        {
            let number = |s: &[u8]| String::from_utf8_lossy(s).parse::<u16>().unwrap_or(0);
            extension = Some((number(&ext[..3]), f64::from(number(&ext[4..]))));
            comment = &comment[7..];
        }
        if let Some((course, speed)) = extension {
            data.insert("course".into(), json!(course));
            data.insert("speed_kn".into(), json!(speed));
        } else {
            let used = extras::extension(comment, data);
            comment = &comment[used..];
        }
    }
    let mut comment = comment.to_vec();
    if let Some(telemetry) = extras::comment_telemetry(&mut comment) {
        data.insert("telemetry".into(), telemetry);
    }
    if let Some(feet) = altitude_feet(&comment) {
        altitude_ft = Some(f64::from(feet));
    }
    if let Some(feet) = altitude_ft {
        data.insert("altitude_m".into(), json!((feet * 0.3048).round()));
    }
    let comment = lossy(&comment);
    if !comment.is_empty() {
        data.insert("comment".into(), json!(comment));
    }
    let mut summary = format!("{:.5}, {:.5}", round5(pos.lat), round5(pos.lon));
    if !wx.is_empty() {
        summary.push(' ');
        summary.push_str(&weather_summary(&wx));
        data.insert("weather".into(), Value::Object(wx));
    }
    if !comment.is_empty() {
        summary.push(' ');
        summary.push_str(&truncate(&comment, 200));
    }
    summary
}

fn weather_summary(wx: &Map<String, Value>) -> String {
    let part = |key: &str, unit: &str| wx.get(key).map(|v| format!("{v}{unit}"));
    [
        part("temperature_c", " °C"),
        part("wind_kmh", " km/h wind"),
        part("humidity_pct", " % RH"),
        part("pressure_hpa", " hPa"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// `_MDHMc220s004g005t077...` (APRS 1.0.1 chapter 12).
fn positionless_weather(info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("weather"));
    let time = info.get(1..9)?;
    if !time.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let time = lossy(time);
    data.insert(
        "report_time".into(),
        json!(format!(
            "{}-{} {}:{} UTC",
            &time[0..2],
            &time[2..4],
            &time[4..6],
            &time[6..8]
        )),
    );
    let mut wx = Map::new();
    let body = &info[9..];
    let used = weather::fields(body, false, &mut wx);
    let comment = lossy(&body[used..]);
    if !comment.is_empty() {
        data.insert("comment".into(), json!(comment));
    }
    if wx.is_empty() {
        return None;
    }
    let summary = format!("weather {}", weather_summary(&wx));
    data.insert("weather".into(), Value::Object(wx));
    Some(summary)
}

/// Status report: an optional `DDHHMMz` time or a Maidenhead locator with a symbol, then text.
fn status(body: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("status"));
    let mut rest = body;
    if rest.len() >= 7 && rest[6] == b'z' && rest[..6].iter().all(u8::is_ascii_digit) {
        let t = lossy(&rest[..6]);
        data.insert(
            "report_time".into(),
            json!(format!("day {} {}:{} UTC", &t[..2], &t[2..4], &t[4..])),
        );
        rest = &rest[7..];
    } else {
        for len in [6, 4] {
            // "GGnn[ss]", symbol table and code, then a space or the end.
            if rest.len() >= len + 2
                && rest[..2].iter().all(|b| (b'A'..=b'R').contains(b))
                && rest[2..4].iter().all(u8::is_ascii_digit)
                && rest[4..len].iter().all(u8::is_ascii_alphabetic)
                && matches!(rest[len], b'/' | b'\\')
                && rest.get(len + 2).is_none_or(|&b| b == b' ')
            {
                data.insert("grid".into(), json!(lossy(&rest[..len])));
                data.insert(
                    "symbol".into(),
                    json!(format!(
                        "{}{}",
                        char::from(rest[len]),
                        char::from(rest[len + 1])
                    )),
                );
                rest = &rest[len + 2..];
                break;
            }
        }
    }
    let text = lossy(rest);
    data.insert("status".into(), json!(text));
    Some(text)
}

fn nmea(info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("nmea"));
    let fix = extras::nmea(&lossy(info))?;
    data.insert("lat".into(), json!(round5(fix.lat)));
    data.insert("lon".into(), json!(round5(fix.lon)));
    if let Some(speed) = fix.speed_kn {
        data.insert("speed_kn".into(), json!(speed));
    }
    if let Some(course) = fix.course {
        data.insert("course".into(), json!(course));
    }
    if let Some(altitude) = fix.altitude_m {
        data.insert("altitude_m".into(), json!(altitude.round()));
    }
    Some(format!("{:.5}, {:.5}", round5(fix.lat), round5(fix.lon)))
}

/// A frame relayed from another network (`}SRC>DEST,PATH:info`), typically by an internet
/// gateway: the inner frame is decoded and named in `third_party`.
fn third_party(body: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    let inner = || -> Option<(String, String, Vec<String>, &[u8])> {
        let at = body.iter().position(|&b| b == b':')?;
        let header = std::str::from_utf8(&body[..at]).ok()?;
        let (source, tail) = header.split_once('>')?;
        let mut hops = tail.split(',');
        let dest = hops.next()?;
        let path: Vec<String> = hops.map(str::to_owned).collect();
        // Internet gateway path elements (q constructs) are not callsigns.
        let plausible = is_callsign(source) && is_callsign(dest.trim_end_matches('*'));
        plausible.then(|| (source.to_owned(), dest.to_owned(), path, &body[at + 1..]))
    };
    let Some((source, dest, path, info)) = inner() else {
        data.insert("type".into(), json!("other"));
        return None;
    };
    data.insert(
        "third_party".into(),
        json!({ "source": source, "dest": dest, "path": path }),
    );
    if info.first() == Some(&b'}') {
        data.insert("type".into(), json!("other"));
        return None;
    }
    let text = decode_info(&dest, info, data);
    if let Some(device) = extras::tocall_device(&dest) {
        data.insert("device".into(), json!(device));
    }
    Some(match text {
        Some(text) => format!("via gateway from {source}: {text}"),
        None => format!("via gateway from {source}"),
    })
}

/// `/A=001234` anywhere in the comment.
fn altitude_feet(comment: &[u8]) -> Option<i32> {
    let at = comment.windows(3).position(|w| w == b"/A=")?;
    let digits = comment.get(at + 3..at + 9)?;
    String::from_utf8_lossy(digits).parse().ok()
}

fn position_report(body: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("position"));
    let pos = plain_position(body).or_else(|| compressed_position(body))?;
    let rest = body.get(pos.rest..).unwrap_or_default();
    Some(put_position(data, &pos, rest))
}

/// `DDMM.mmN/DDDMM.mmE$` (spaces mark ambiguity and count as zeros).
fn plain_position(body: &[u8]) -> Option<Position> {
    let lat = body.get(..8)?;
    let table = *body.get(8)?;
    let lon = body.get(9..18)?;
    let code = *body.get(18)?;
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(f64::from(b - b'0')),
        b' ' => Some(0.0),
        _ => None,
    };
    if lat[4] != b'.' || lon[5] != b'.' {
        return None;
    }
    let lat_deg = digit(lat[0])? * 10.0 + digit(lat[1])?;
    let lat_min =
        digit(lat[2])? * 10.0 + digit(lat[3])? + (digit(lat[5])? * 10.0 + digit(lat[6])?) / 100.0;
    let lon_deg = digit(lon[0])? * 100.0 + digit(lon[1])? * 10.0 + digit(lon[2])?;
    let lon_min =
        digit(lon[3])? * 10.0 + digit(lon[4])? + (digit(lon[6])? * 10.0 + digit(lon[7])?) / 100.0;
    let mut latitude = lat_deg + lat_min / 60.0;
    let mut longitude = lon_deg + lon_min / 60.0;
    match lat[7] {
        b'N' => {}
        b'S' => latitude = -latitude,
        _ => return None,
    }
    match lon[8] {
        b'E' => {}
        b'W' => longitude = -longitude,
        _ => return None,
    }
    if latitude.abs() > 90.0 || longitude.abs() > 180.0 {
        return None;
    }
    let blanks = lat[..7].iter().filter(|&&b| b == b' ').count();
    Some(Position {
        lat: latitude,
        lon: longitude,
        table: char::from(table),
        code: char::from(code),
        rest: 19,
        course_speed: None,
        altitude_ft: None,
        range_miles: None,
        ambiguity: u8::try_from(blanks).unwrap_or(0),
    })
}

fn base91(chars: &[u8]) -> Option<f64> {
    let mut value = 0.0;
    for &c in chars {
        if !(33..=124).contains(&c) {
            return None;
        }
        value = value * 91.0 + f64::from(c - 33);
    }
    Some(value)
}

/// Compressed position: symbol table, 4+4 base-91 characters, symbol code, 2 course/speed
/// characters, compression type (13 bytes).
fn compressed_position(body: &[u8]) -> Option<Position> {
    let table = *body.first()?;
    if !(table == b'/'
        || table == b'\\'
        || table.is_ascii_uppercase()
        || (b'a'..=b'j').contains(&table))
    {
        return None;
    }
    let lat = 90.0 - base91(body.get(1..5)?)? / 380_926.0;
    let lon = -180.0 + base91(body.get(5..9)?)? / 190_463.0;
    let code = *body.get(9)?;
    let (c, s) = (*body.get(10)?, *body.get(11)?);
    // The meaning of the two `cs` bytes depends on the compression type byte (APRS 1.0.1
    // chapter 9): a GGA source means altitude, `{` a radio range, else course and speed.
    let kind = *body.get(12)?;
    let (mut course_speed, mut altitude_ft, mut range_miles) = (None, None, None);
    let speed_byte = i32::from(s) - 33;
    if c != b' ' && speed_byte >= 0 {
        if kind >= 33 && (kind - 33) & 0x18 == 0x10 && (b'!'..=b'{').contains(&c) {
            altitude_ft = Some(1.002_f64.powi(i32::from(c - 33) * 91 + speed_byte));
        } else if c == b'{' {
            range_miles = Some(2.0 * 1.08_f64.powi(speed_byte));
        } else if (b'!'..=b'z').contains(&c) {
            let course = u16::from(c - 33) * 4;
            let speed = 1.08_f64.powi(speed_byte) - 1.0;
            course_speed = Some((course, (speed * 10.0).round() / 10.0));
        }
    }
    // An uncompressed table character 'a'..'j' stands for overlay digits 0-9.
    let table = if (b'a'..=b'j').contains(&table) {
        char::from(b'0' + (table - b'a'))
    } else {
        char::from(table)
    };
    Some(Position {
        lat,
        lon,
        table,
        code: char::from(code),
        rest: 13,
        course_speed,
        altitude_ft,
        range_miles,
        ambiguity: 0,
    })
}

fn object(info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("object"));
    let name = lossy(info.get(1..10)?);
    data.insert("name".into(), json!(name));
    data.insert("live".into(), json!(info.get(10) == Some(&b'*')));
    let body = info.get(18..)?;
    let pos = plain_position(body).or_else(|| compressed_position(body))?;
    let rest = body.get(pos.rest..).unwrap_or_default();
    let text = put_position(data, &pos, rest);
    Some(format!("{name} {text}"))
}

fn item(info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("item"));
    let end = info
        .iter()
        .take(11)
        .skip(1)
        .position(|&b| b == b'!' || b == b'_')?
        + 1;
    let name = lossy(&info[1..end]);
    data.insert("name".into(), json!(name));
    data.insert("live".into(), json!(info[end] == b'!'));
    let body = info.get(end + 1..)?;
    let pos = plain_position(body).or_else(|| compressed_position(body))?;
    let rest = body.get(pos.rest..).unwrap_or_default();
    let text = put_position(data, &pos, rest);
    Some(format!("{name} {text}"))
}

fn message(info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("message"));
    // ":ADDRESSEE:text{id" with the addressee padded to nine characters
    let addressee = lossy(info.get(1..10)?);
    if info.get(10) != Some(&b':') {
        return None;
    }
    let body = &info[11..];
    let (text, id) = match body.iter().rposition(|&b| b == b'{') {
        Some(at) => (&body[..at], Some(lossy(&body[at + 1..]))),
        None => (body, None),
    };
    let text = lossy(text);
    data.insert("addressee".into(), json!(addressee));
    data.insert("message".into(), json!(text));
    if let Some(id) = id.filter(|id| !id.is_empty()) {
        data.insert("message_id".into(), json!(id));
    }
    let acknowledged = |prefix: &str| {
        text.strip_prefix(prefix)
            .filter(|n| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric()))
    };
    let kind = if let Some(n) = acknowledged("ack") {
        data.insert("message_id".into(), json!(n));
        Some("ack")
    } else if let Some(n) = acknowledged("rej") {
        data.insert("message_id".into(), json!(n));
        Some("rej")
    } else if addressee.starts_with("BLN") {
        Some("bulletin")
    } else if addressee.starts_with("NWS") {
        Some("weather alert")
    } else {
        None
    };
    if let Some(kind) = kind {
        data.insert("message_kind".into(), json!(kind));
    }
    if let Some(definition) = extras::telemetry_definition(&text) {
        data.insert("telemetry_def".into(), definition);
    }
    Some(format!("to {addressee}: {text}"))
}

/// Mic-E: latitude in the destination address, longitude / speed / course in the information
/// field (APRS 1.0.1 chapter 10).
fn mic_e(dest: &str, info: &[u8], data: &mut Map<String, Value>) -> Option<String> {
    data.insert("type".into(), json!("mic-e"));
    let dest = dest.trim_end_matches('*').as_bytes();
    if dest.len() < 6 || info.len() < 9 {
        return None;
    }
    let decode = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'J' => Some(c - b'A'),
        b'P'..=b'Y' => Some(c - b'P'),
        b'K' | b'L' | b'Z' => Some(0), // position ambiguity
        _ => None,
    };
    let mut digits = [0_u8; 6];
    for (digit, &c) in digits.iter_mut().zip(dest) {
        *digit = decode(c)?;
    }
    // The N/S, longitude offset and E/W bits are set by the characters P-Z.
    let flags: Vec<bool> = dest[..6].iter().map(|&c| c >= b'P').collect();
    let lat_deg = f64::from(digits[0]) * 10.0 + f64::from(digits[1]);
    let lat_min = f64::from(digits[2]) * 10.0
        + f64::from(digits[3])
        + (f64::from(digits[4]) * 10.0 + f64::from(digits[5])) / 100.0;
    let mut latitude = lat_deg + lat_min / 60.0;
    if !flags[3] {
        latitude = -latitude;
    }
    let mut degrees = i32::from(info[1]) - 28;
    if flags[4] {
        degrees += 100;
    }
    if degrees >= 190 {
        degrees -= 190;
    } else if degrees >= 180 {
        degrees -= 80;
    }
    let mut minutes = i32::from(info[2]) - 28;
    if minutes >= 60 {
        minutes -= 60;
    }
    let hundredths = i32::from(info[3]) - 28;
    let mut longitude =
        f64::from(degrees) + (f64::from(minutes) + f64::from(hundredths) / 100.0) / 60.0;
    if flags[5] {
        longitude = -longitude;
    }
    let speed_tens = i32::from(info[4]) - 28;
    let combined = i32::from(info[5]) - 28;
    let course_low = i32::from(info[6]) - 28;
    let mut speed = speed_tens * 10 + combined / 10;
    if speed >= 800 {
        speed -= 800;
    }
    let mut course = (combined % 10) * 100 + course_low;
    if course >= 400 {
        course -= 400;
    }
    if latitude.abs() > 90.0 || longitude.abs() > 180.0 || !(0..=360).contains(&course) {
        return None;
    }
    let pos = Position {
        lat: latitude,
        lon: longitude,
        table: char::from(info[8]),
        code: char::from(info[7]),
        rest: 0,
        course_speed: Some((u16::try_from(course).ok()?, f64::from(speed))),
        altitude_ft: None,
        range_miles: None,
        ambiguity: u8::try_from(
            dest[..6]
                .iter()
                .filter(|&&c| matches!(c, b'K' | b'L' | b'Z'))
                .count(),
        )
        .unwrap_or(0),
    };
    let status = extras::mic_e_status(dest);
    let (device, mut rest) = extras::mic_e_device(info.get(9..).unwrap_or_default());
    // "xxx}": altitude in metres above 10 km below sea level, base 91.
    let mut altitude = None;
    if rest.get(3) == Some(&b'}')
        && let Some(value) = base91(&rest[..3])
    {
        altitude = Some(value - 10_000.0);
        rest = &rest[4..];
    }
    let text = put_position(data, &pos, rest);
    if let Some(altitude) = altitude {
        data.insert("altitude_m".into(), json!(altitude));
    }
    if let Some(device) = device {
        data.insert("device".into(), json!(device));
    }
    match status {
        Some((status, emergency)) => {
            data.insert("mice_status".into(), json!(status));
            if emergency {
                data.insert("emergency".into(), json!(true));
                return Some(text);
            }
            Some(format!("{text} ({status})"))
        }
        None => Some(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(line: &str) -> Value {
        parse_line(line).expect("parsed")["data"].clone()
    }

    #[test]
    fn plain_position_with_comment() {
        let d = data("[0.3] N0CALL-9>APRS,WIDE1-1,WIDE2-1:!5230.50N/01324.30E>Superhet APRS test");
        assert_eq!(d["source"], "N0CALL-9");
        assert_eq!(d["dest"], "APRS");
        assert_eq!(d["path"], json!(["WIDE1-1", "WIDE2-1"]));
        assert_eq!(d["type"], "position");
        assert_eq!(d["lat"], 52.50833);
        assert_eq!(d["lon"], 13.405);
        assert_eq!(d["symbol"], "/>");
        assert_eq!(d["comment"], "Superhet APRS test");
        assert_eq!(
            d["summary"],
            "N0CALL-9: 52.50833, 13.40500 Superhet APRS test"
        );
    }

    #[test]
    fn southern_western_with_extension_and_altitude() {
        let d = data("[0L] N0CALL>APRS:=3345.00S/07012.00W>088/036Rolling/A=001000");
        assert_eq!(d["lat"], -33.75);
        assert_eq!(d["lon"], -70.2);
        assert_eq!(d["course"], 88);
        assert_eq!(d["speed_kn"], 36.0);
        assert_eq!(d["altitude_m"], 305.0);
        assert_eq!(d["comment"], "Rolling/A=001000");
    }

    #[test]
    fn position_with_timestamp() {
        let d = data("[0.4] N0CALL>APRS,WIDE2-1*:@092345z4903.50N/07201.75W>Test");
        assert_eq!(d["path"], json!(["WIDE2-1*"]));
        assert_eq!(d["lat"], 49.05833);
        assert_eq!(d["lon"], -72.02917);
    }

    #[test]
    fn compressed_position_example() {
        // APRS 1.0.1 chapter 9 example: 49 30.00 N, 72 45.00 W
        let d = data("[0.3] N0CALL>APRS:!/5L!!<*e7> sT");
        assert_eq!(d["type"], "position");
        assert_eq!(d["lat"], 49.5);
        assert_eq!(d["lon"], -72.75);
        assert_eq!(d["symbol"], "/>");
    }

    #[test]
    fn message_with_id() {
        let d = data("[0.3] N0CALL-7>APRS,WIDE2-1::N0CALL-1 :Hello from Superhet{42");
        assert_eq!(d["type"], "message");
        assert_eq!(d["addressee"], "N0CALL-1");
        assert_eq!(d["message"], "Hello from Superhet");
        assert_eq!(d["message_id"], "42");
        assert_eq!(d["summary"], "N0CALL-7: to N0CALL-1: Hello from Superhet");
    }

    #[test]
    fn status_and_unknown() {
        let d = data("[0.3] N0CALL>APRS:>Testing without digipeaters");
        assert_eq!(d["type"], "status");
        assert_eq!(d["status"], "Testing without digipeaters");
        let d = data("[0.3] N0CALL>APRS:{ user defined");
        assert_eq!(d["type"], "other");
        assert_eq!(d["summary"], "N0CALL: { user defined");
    }

    #[test]
    fn object_and_item() {
        let d = data("[0.3] N0CALL>APRS:;LEADER   *092345z4903.50N/07201.75W>088/036");
        assert_eq!(d["type"], "object");
        assert_eq!(d["name"], "LEADER");
        assert_eq!(d["live"], true);
        assert_eq!(d["lat"], 49.05833);
        let d = data("[0.3] N0CALL>APRS:)AID #2!4903.50N/07201.75WA");
        assert_eq!(d["type"], "item");
        assert_eq!(d["name"], "AID #2");
    }

    #[test]
    fn mic_e_example() {
        // 52 30.50 N 013 24.30 E, 20 kn, course 251, symbol "/>" (built by
        // scripts/gen-plugin-recordings.py; direwolf decodes the frame to the same values).
        let d = data("[0.3] N0CALL-5>523P50,WIDE1-1:`)4:<0x1e><0x1e>O>/Mic-E test");
        assert_eq!(d["type"], "mic-e");
        assert_eq!(d["lat"], 52.50833);
        assert_eq!(d["lon"], 13.405);
        assert_eq!(d["speed_kn"], 20.0);
        assert_eq!(d["course"], 251);
        assert_eq!(d["symbol"], "/>");
        assert_eq!(d["comment"], "Mic-E test");
    }

    // The examples below are the ones printed in the APRS 1.0.1 protocol reference, with the
    // values it states (converted to metric units).

    fn info(dest: &str, text: &str) -> Value {
        data(&format!("[0.3] N0CALL>{dest}:{text}"))
    }

    #[test]
    fn positionless_weather_report() {
        let d = info("APRS", "_10090556c220s004g005t077r000p000P000h50b09900wRSW");
        assert_eq!(d["type"], "weather");
        assert_eq!(d["report_time"], "10-09 05:56 UTC");
        assert_eq!(
            d["weather"],
            json!({
                "wind_dir_deg": 220, "wind_kmh": 6.4, "gust_kmh": 8.0, "temperature_c": 25.0,
                "rain_1h_mm": 0.0, "rain_24h_mm": 0.0, "rain_midnight_mm": 0.0,
                "humidity_pct": 50.0, "pressure_hpa": 990.0
            })
        );
        assert_eq!(d["comment"], "wRSW");
    }

    #[test]
    fn unknown_weather_values_are_absent() {
        let d = info("APRS", "_10090556c...s...g...t...P012Jim");
        assert_eq!(d["weather"], json!({ "rain_midnight_mm": 3.0 }));
        assert_eq!(d["comment"], "Jim");
    }

    #[test]
    fn implausible_weather_values_are_not_measurements() {
        let d = info("APRS", "_10090556c220s004g005t077b00000");
        assert!(d["weather"].get("pressure_hpa").is_none());
        let d = info("APRS", "!4903.50N/07201.75W_220/004g005t077l4.2V");
        assert!(d["weather"].get("luminosity_wm2").is_none());
        assert_eq!(d["comment"], "l4.2V");
    }

    #[test]
    fn weather_in_a_position_comment() {
        let d = info(
            "APRS",
            "@092345z4903.50N/07201.75W_220/004g005t-07r000p000P000h50b09900wRSW",
        );
        assert_eq!(d["weather"]["wind_dir_deg"], 220);
        assert_eq!(d["weather"]["wind_kmh"], 6.4);
        assert_eq!(d["weather"]["temperature_c"], -21.7);
        assert_eq!(d["comment"], "wRSW");
        assert!(d.get("course").is_none() && d.get("speed_kn").is_none());
        let d = info("APRS", "=/5L!!<*e7_7P[g005t077r000p000P000h50b09900wRSW");
        assert_eq!(d["weather"]["wind_dir_deg"], 88);
        assert_eq!(d["weather"]["wind_kmh"], 67.0);
        assert_eq!(d["weather"]["temperature_c"], 25.0);
    }

    #[test]
    fn phg_and_range() {
        let d = info("APRS", "=4903.50N/07201.75W#PHG5132");
        assert_eq!(
            d["phg"],
            json!({
                "power_w": 25, "height_m": 6.1, "gain_db": 3, "direction_deg": 90,
                "range_km": 12.8
            })
        );
        assert!(d.get("comment").is_none());
        let d = info("APRS", "@092345z4903.50N/07201.75W>RNG0050");
        assert_eq!(d["range_km"], 80.5);
    }

    #[test]
    fn compressed_course_range_and_altitude() {
        let d = info("APRS", "=/5L!!<*e7>7P[");
        assert_eq!(d["course"], 88);
        assert_eq!(d["speed_kn"], 36.2);
        // "a radio range of 20 miles"
        let d = info("APRS", "=/5L!!<*e7>{?!");
        assert_eq!(d["range_km"], 32.4);
        assert!(d.get("speed_kn").is_none());
        // "an altitude of 10004 feet"
        let d = info("APRS", "=/5L!!<*e7OS]S");
        assert_eq!(d["altitude_m"], 3049.0);
        assert!(d.get("course").is_none());
    }

    #[test]
    fn mic_e_status_altitude_and_device() {
        // Chapter 10: longitude 112 deg 7.74 min W, 20 kn, 251 deg, jeep; destination S32...
        // is "M3: Returning". Latitude 33 deg 25.64 min N.
        let d = info("S32UVT", "`(_fn\"Oj/]\"4T}=");
        assert_eq!(d["lat"], 33.42733);
        assert_eq!(d["lon"], -112.129);
        assert_eq!(d["speed_kn"], 20.0);
        assert_eq!(d["course"], 251);
        assert_eq!(d["symbol"], "/j");
        assert_eq!(d["mice_status"], "Returning");
        // "200 feet = 61 meters" is encoded as "4T}
        assert_eq!(d["altitude_m"], 61.0);
        assert_eq!(d["device"], "Kenwood TM-D710");
        assert!(d.get("comment").is_none() && d.get("emergency").is_none());
    }

    #[test]
    fn mic_e_message_types() {
        // Chapter 10 examples: S32 standard M3, F2D custom C2, 234 emergency.
        let status = |dest: &str| extras::mic_e_status(dest.as_bytes());
        assert_eq!(status("S32"), Some(("Returning".into(), false)));
        assert_eq!(status("F2D"), Some(("Custom-2".into(), false)));
        assert_eq!(status("234"), Some(("Emergency".into(), true)));
        assert_eq!(status("PA2"), None);
        let d = info("332UVT", "`(_fn\"Oj/");
        assert_eq!(d["emergency"], true);
        assert!(
            d["summary"]
                .as_str()
                .is_some_and(|s| s.contains("EMERGENCY"))
        );
    }

    #[test]
    fn telemetry_reports_and_definitions() {
        let d = info("APRS", "T#005,199,000,255,073,123,01101001");
        assert_eq!(
            d["telemetry"],
            json!({ "seq": "005", "analog": [199.0, 0.0, 255.0, 73.0, 123.0], "bits": "01101001" })
        );
        assert_eq!(
            info("APRS", "T#MIC199,000,255,073,123,01101001")["telemetry"]["seq"],
            "MIC"
        );
        let message = |body: &str| info("APRS", &format!(":N0QBF-11 :{body}"));
        let d = message("PARM.Battery,Btemp,ATemp,Pres,Alt,Camra,Chut,Sun,10m,ATV");
        assert_eq!(d["telemetry_def"]["names"][3], "Pres");
        let d = message("UNIT.v/100,deg.F,deg.F,Mbar,Kft,Click,OPEN,on,on,hi");
        assert_eq!(d["telemetry_def"]["units"][0], "v/100");
        let d = message("EQNS.0,5.2,0,0,.53,-32,3,4.39,49,-32,3,18,1,2,3");
        assert_eq!(d["telemetry_def"]["coefficients"][1], 5.2);
        assert_eq!(d["telemetry_def"]["coefficients"][14], 3.0);
        let d = message("BITS.10110000,N0QBF's Big Balloon");
        assert_eq!(d["telemetry_def"]["sense"], "10110000");
        assert_eq!(d["telemetry_def"]["project"], "N0QBF's Big Balloon");
    }

    #[test]
    fn base91_comment_telemetry() {
        // Base-91 pairs: "!!" is 0, "\"!" is 91.
        let d = info("APRS", "!4903.50N/07201.75W>hi there|\"!\"!|");
        assert_eq!(d["telemetry"], json!({ "seq": "91", "analog": [91] }));
        assert_eq!(d["comment"], "hi there");
        let d = info("APRS", "!4903.50N/07201.75W>QRV |ECHO| on 145.500");
        assert!(d.get("telemetry").is_none());
        assert_eq!(d["comment"], "QRV |ECHO| on 145.500");
        let d = info("APRS", "!4903.50N/07201.75W>a|b");
        assert!(d.get("telemetry").is_none());
        assert_eq!(d["comment"], "a|b");
    }

    #[test]
    fn status_time_and_locator() {
        let d = info("APRS", ">092345zNet Control Center");
        assert_eq!(d["report_time"], "day 09 23:45 UTC");
        assert_eq!(d["status"], "Net Control Center");
        let d = info("APRS", ">IO91SX/- My house");
        assert_eq!((&d["grid"], &d["symbol"]), (&json!("IO91SX"), &json!("/-")));
        assert_eq!(d["status"], "My house");
        let d = info("APRS", ">IO91/G");
        assert_eq!(d["grid"], "IO91");
    }

    #[test]
    fn message_kinds() {
        let d = info("APRS", ":KB2ICI-14:ack003");
        assert_eq!(
            (&d["message_kind"], &d["message_id"]),
            (&json!("ack"), &json!("003"))
        );
        let d = info("APRS", ":BLN3     :Snow expected in Tampa RSN");
        assert_eq!(d["message_kind"], "bulletin");
        let d = info("APRS", ":N0CALL   :acknowledged, thanks");
        assert!(d.get("message_kind").is_none());
    }

    #[test]
    fn nmea_sentences() {
        let d = info(
            "APRS",
            "$GPRMC,063909,A,3349.4302,N,11700.3721,W,43.022,89.3,291099,13.6,E*52",
        );
        assert_eq!(d["type"], "nmea");
        assert_eq!(
            (&d["lat"], &d["lon"]),
            (&json!(33.82384), &json!(-117.00620))
        );
        assert_eq!((&d["speed_kn"], &d["course"]), (&json!(43.022), &json!(89)));
        let d = info(
            "APRS",
            "$GPGGA,102705,5157.9762,N,00029.3256,W,1,04,2.0,75.7,M,47.6,M,,*62",
        );
        assert_eq!(d["altitude_m"], 76.0);
        assert_eq!(d["lat"], 51.96627);
        // A wrong checksum gives no position.
        let d = info(
            "APRS",
            "$GPGGA,102705,5157.9762,N,00029.3256,W,1,04,2.0,75.7,M,47.6,M,,*63",
        );
        assert!(d.get("lat").is_none());
    }

    #[test]
    fn third_party_frames_and_devices() {
        let d = info(
            "APDW16",
            "}N0CALL-7>APDR16,TCPIP,GATE*:!4903.50N/07201.75W>Hi",
        );
        assert_eq!(d["third_party"]["source"], "N0CALL-7");
        assert_eq!(d["type"], "position");
        assert_eq!(d["lat"], 49.05833);
        assert_eq!(d["device"], "APRSdroid");
        assert_eq!(info("APDW16", ">x")["device"], "Dire Wolf");
        assert!(info("APRS", ">x").get("device").is_none());
        assert!(info("APZ123", ">x").get("device").is_none());
    }

    #[test]
    fn position_ambiguity() {
        let d = info("APRS", "!49  .  N/072  .  W>");
        assert_eq!(d["ambiguity"], 4);
    }

    #[test]
    fn escapes_are_undone() {
        assert_eq!(unescape("a<0x1c>b<0xff>"), vec![b'a', 0x1c, b'b', 0xff]);
        assert_eq!(unescape("<0xzz><0x1"), b"<0xzz><0x1".to_vec());
    }

    #[test]
    fn rejects_non_frames() {
        assert!(parse_line("Dire Wolf version 1.6").is_none());
        assert!(parse_line("N0CALL audio level = 80(42/41)   [NONE]   |||||||__").is_none());
        assert!(parse_line("Position, normal car (side view)").is_none());
        assert!(parse_line("[0.3] not a callsign>APRS:!x").is_none());
        assert!(parse_line("[0.3] N0CALL>APRS,bad path!:x").is_none());
    }

    #[test]
    fn config_check() {
        assert!(check_config(&Value::Null).is_ok());
        assert!(check_config(&json!({})).is_ok());
        assert!(check_config(&json!({"a": 1})).is_err());
    }
}
