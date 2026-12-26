//! The smaller parts of APRS: Mic-E status and device, data extensions (PHG, range), telemetry
//! (messages and the base-91 form in comments), NMEA sentences and the device a destination
//! address names.

use serde_json::{Map, Value, json};

const KM_PER_MILE: f64 = 1.609_344;
const M_PER_FOOT: f64 = 0.3048;

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// The Mic-E message bits of the first three destination characters (APRS 1.0.1 chapter 10):
/// the status text and whether it is the emergency. A mix of standard and custom bits is
/// "unknown" and gives nothing.
pub fn mic_e_status(dest: &[u8]) -> Option<(String, bool)> {
    let (mut bits, mut standard, mut custom) = (0_u8, false, false);
    for &c in dest.get(..3)? {
        let one = match c {
            b'P'..=b'Z' => {
                standard = true;
                1
            }
            b'A'..=b'K' => {
                custom = true;
                1
            }
            _ => 0,
        };
        bits = (bits << 1) | one;
    }
    if standard && custom {
        return None;
    }
    if bits == 0 {
        return Some(("Emergency".into(), true));
    }
    let number = 7 - bits;
    let text = if custom {
        format!("Custom-{number}")
    } else {
        [
            "Off Duty",
            "En Route",
            "In Service",
            "Returning",
            "Committed",
            "Special",
            "Priority",
        ][usize::from(number)]
        .to_owned()
    };
    Some((text, false))
}

/// The radio named by the type bytes around a Mic-E status text (aprs-deviceid database), and
/// the text without them.
pub fn mic_e_device(text: &[u8]) -> (Option<&'static str>, &[u8]) {
    let Some((&first, rest)) = text.split_first() else {
        return (None, text);
    };
    match first {
        b'>' | b']' => {
            let (model, cut) = match (first, rest.last()) {
                (b'>', Some(b'=')) => ("Kenwood TH-D72", 1),
                (b'>', Some(b'^')) => ("Kenwood TH-D74", 1),
                (b'>', Some(b'&')) => ("Kenwood TH-D75", 1),
                (b'>', _) => ("Kenwood TH-D7", 0),
                (_, Some(b'=')) => ("Kenwood TM-D710", 1),
                (_, Some(b'&')) => ("Kenwood TM-D750", 1),
                _ => ("Kenwood TM-D700", 0),
            };
            (Some(model), &rest[..rest.len() - cut])
        }
        b'`' | b'\'' => {
            let known = rest.len().checked_sub(2).and_then(|at| {
                let model = match &rest[at..] {
                    b"_ " => "Yaesu VX-8",
                    b"_\"" => "Yaesu FTM-350",
                    b"_#" => "Yaesu VX-8G",
                    b"_$" => "Yaesu FT1D",
                    b"_%" => "Yaesu FTM-400DR",
                    b"_(" => "Yaesu FT2D",
                    b"_)" => "Yaesu FTM-100D",
                    b"_0" => "Yaesu FT3D",
                    b"_1" => "Yaesu FTM-300D",
                    b"_2" => "Yaesu FTM-200D",
                    b"_3" => "Yaesu FT5D",
                    b"_4" => "Yaesu FTM-500D",
                    b"(5" => "AnyTone D578UV",
                    b"(8" => "AnyTone D878UV",
                    b"|3" => "Byonics TinyTrak3",
                    b"|4" => "Byonics TinyTrak4",
                    b"[1" => "APRSdroid",
                    _ => return None,
                };
                Some((model, at))
            });
            match known {
                Some((model, at)) => (Some(model), &rest[..at]),
                None => (None, rest),
            }
        }
        _ => (None, text),
    }
}

/// The software or radio a destination address (tocall) names; only unambiguous ones.
pub fn tocall_device(dest: &str) -> Option<&'static str> {
    let dest = dest.trim_end_matches('*');
    let dest = dest.split_once('-').map_or(dest, |(call, _)| call);
    let exact = match dest {
        "APK003" => Some("Kenwood TH-D72"),
        "APK004" => Some("Kenwood TH-D74"),
        "APK005" => Some("Kenwood TH-D75"),
        "APK103" => Some("Kenwood TM-D750"),
        "APAT51" => Some("AnyTone AT-D578"),
        "APAT81" => Some("AnyTone AT-D878"),
        "APRARX" => Some("radiosonde_auto_rx"),
        "APY01D" => Some("Yaesu FT1D"),
        "APY02D" => Some("Yaesu FT2D"),
        "APY05D" => Some("Yaesu FT5D"),
        "APY300" => Some("Yaesu FTM-300D"),
        "APY400" => Some("Yaesu FTM-400"),
        "APY500" => Some("Yaesu FTM-500D"),
        _ => None,
    };
    if exact.is_some() {
        return exact;
    }
    if dest.len() != 6 {
        return None;
    }
    [
        ("APK0", "Kenwood TH-D7"),
        ("APK1", "Kenwood TM-D700"),
        ("APDR", "APRSdroid"),
        ("APDW", "Dire Wolf"),
        ("APRX", "Aprx"),
        ("APOT", "Argent OpenTracker"),
        ("APU1", "UI-View16"),
        ("APWW", "APRSIS32"),
        ("APBM", "BrandMeister DMR"),
        ("APNU", "UIdigi"),
        ("APNW", "WX3in1"),
        ("APLRG", "LoRa iGate (CA2RXU)"),
        ("APLRT", "LoRa tracker (CA2RXU)"),
    ]
    .iter()
    .find(|(prefix, _)| dest.starts_with(prefix))
    .map(|(_, name)| *name)
}

/// `PHGphgd` or `RNGrrrr` right after the symbol; returns the bytes used.
pub fn extension(comment: &[u8], data: &mut Map<String, Value>) -> usize {
    let Some(ext) = comment.get(..7) else {
        return 0;
    };
    if let Some(digits) = ext.strip_prefix(b"RNG")
        && digits.iter().all(u8::is_ascii_digit)
    {
        let miles = digits
            .iter()
            .fold(0.0, |a, d| a * 10.0 + f64::from(d - b'0'));
        data.insert("range_km".into(), json!(round1(miles * KM_PER_MILE)));
        return 7;
    }
    let Some(code) = ext.strip_prefix(b"PHG") else {
        return 0;
    };
    let (p, h, g, d) = (code[0], code[1], code[2], code[3]);
    // The height code may go beyond '9' (balloons, satellites); bounded to keep it sane.
    if !(p.is_ascii_digit() && g.is_ascii_digit() && d.is_ascii_digit())
        || !(b'0'..=b'P').contains(&h)
    {
        return 0;
    }
    let digit = |b: u8| f64::from(b - b'0');
    let mut phg = Map::new();
    phg.insert("power_w".into(), json!(u32::from(p - b'0').pow(2)));
    let height_ft = 10.0 * 2_f64.powi(i32::from(h - b'0'));
    phg.insert("height_m".into(), json!(round1(height_ft * M_PER_FOOT)));
    phg.insert("gain_db".into(), json!(g - b'0'));
    // 0 is omnidirectional, 9 is not defined.
    if (b'1'..=b'8').contains(&d) {
        phg.insert("direction_deg".into(), json!(u16::from(d - b'0') * 45));
    }
    let power = digit(p) * digit(p);
    let gain = 10_f64.powf(digit(g) / 10.0);
    let miles = (2.0 * height_ft * ((power / 10.0) * (gain / 2.0)).sqrt()).sqrt();
    phg.insert("range_km".into(), json!(round1(miles * KM_PER_MILE)));
    data.insert("phg".into(), Value::Object(phg));
    7
}

fn base91_pair(pair: &[u8]) -> Option<u16> {
    let digit = |c: u8| (33..=123).contains(&c).then(|| u16::from(c - 33));
    Some(digit(pair[0])? * 91 + digit(pair[1])?)
}

/// Base-91 telemetry `|ssaa...|` at the end of a comment (only a `!DAO!` group may follow): the
/// sequence, one to five analog values and, after five, the eight digital ones. Removes it from
/// the comment. Elsewhere, bars are just text.
pub fn comment_telemetry(comment: &mut Vec<u8>) -> Option<Value> {
    let mut end = comment.trim_ascii_end().len();
    if let [.., b'!', _, _, _, b'!'] = comment[..end] {
        end = comment[..end - 5].trim_ascii_end().len();
    }
    let close = end.checked_sub(1).filter(|&at| comment[at] == b'|')?;
    let start = comment[..close].iter().rposition(|&b| b == b'|')?;
    let len = close - start - 1;
    if !(4..=14).contains(&len) || len % 2 != 0 {
        return None;
    }
    let values: Option<Vec<u16>> = comment[start + 1..start + 1 + len]
        .chunks(2)
        .map(base91_pair)
        .collect();
    let values = values?;
    let mut out = Map::new();
    out.insert("seq".into(), json!(values[0].to_string()));
    out.insert("analog".into(), json!(&values[1..values.len().min(6)]));
    if let Some(&bits) = values.get(6) {
        // The least significant bit is channel B1.
        let bits: String = (0..8)
            .map(|n| if bits >> n & 1 == 1 { '1' } else { '0' })
            .collect();
        out.insert("bits".into(), json!(bits));
    }
    comment.drain(start..start + len + 2);
    Some(Value::Object(out))
}

/// A telemetry report `T#sss,a1,a2,a3,a4,a5,bbbbbbbb` (the text after `T#`).
pub fn telemetry_report(text: &str) -> Option<Value> {
    // "T#MIC199,..." may omit the comma after MIC.
    let (seq, rest) = match text.strip_prefix("MIC") {
        Some(rest) => ("MIC", rest.strip_prefix(',').unwrap_or(rest)),
        None => text.split_once(',')?,
    };
    let mut fields = rest.split(',');
    let mut analog = Vec::new();
    for field in fields.by_ref().take(5) {
        let value: f64 = field.trim().parse().ok().filter(|v: &f64| v.is_finite())?;
        analog.push(value);
    }
    if analog.is_empty() {
        return None;
    }
    let mut out = Map::new();
    out.insert("seq".into(), json!(seq));
    out.insert("analog".into(), json!(analog));
    if let Some(bits) = fields.next().and_then(|f| f.get(..8))
        && bits.bytes().all(|b| b == b'0' || b == b'1')
    {
        out.insert("bits".into(), json!(bits));
    }
    Some(Value::Object(out))
}

/// The messages that describe a station's telemetry channels (`PARM.`, `UNIT.`, `EQNS.`,
/// `BITS.`), addressed to the station itself.
pub fn telemetry_definition(text: &str) -> Option<Value> {
    let (kind, rest) = text.split_at_checked(5)?;
    let list = || -> Vec<&str> { rest.split(',').take(13).map(str::trim).collect() };
    let out = match kind {
        "PARM." => json!({ "kind": "PARM", "names": list() }),
        "UNIT." => json!({ "kind": "UNIT", "units": list() }),
        "EQNS." => {
            let values: Option<Vec<f64>> = rest
                .split(',')
                .take(15)
                .map(|v| v.trim().parse().ok().filter(|v: &f64| v.is_finite()))
                .collect();
            json!({ "kind": "EQNS", "coefficients": values? })
        }
        "BITS." => {
            let (bits, project) = rest.split_once(',').unwrap_or((rest, ""));
            if bits.is_empty() || !bits.bytes().all(|b| b == b'0' || b == b'1') {
                return None;
            }
            json!({ "kind": "BITS", "sense": bits, "project": project.trim() })
        }
        _ => return None,
    };
    Some(out)
}

/// What a raw NMEA sentence tells: `RMC` (position, speed, course) and `GGA` (position,
/// altitude), with a valid fix and, when present, a correct checksum.
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub speed_kn: Option<f64>,
    pub course: Option<u16>,
    pub altitude_m: Option<f64>,
}

pub fn nmea(sentence: &str) -> Option<Fix> {
    let body = sentence.trim().strip_prefix('$')?;
    let body = match body.split_once('*') {
        Some((body, sum)) => {
            let expected = u8::from_str_radix(sum.get(..2)?, 16).ok()?;
            if body.bytes().fold(0, |a, b| a ^ b) != expected {
                return None;
            }
            body
        }
        None => body,
    };
    let f: Vec<&str> = body.split(',').collect();
    let number =
        |i: usize| -> Option<f64> { f.get(i)?.parse().ok().filter(|v: &f64| v.is_finite()) };
    // "ddmm.mmmm" followed by the hemisphere.
    let angle = |i: usize, negative: &str, positive: &str, limit: f64| -> Option<f64> {
        let raw = number(i)?;
        let degrees = (raw / 100.0).trunc();
        let value = degrees + (raw - degrees * 100.0) / 60.0;
        let hemisphere = *f.get(i + 1)?;
        let value = if hemisphere == negative {
            -value
        } else if hemisphere == positive {
            value
        } else {
            return None;
        };
        (value.abs() <= limit).then_some(value)
    };
    let kind = f.first()?.get(2..)?;
    match kind {
        "RMC" if f.get(2) == Some(&"A") => Some(Fix {
            lat: angle(3, "S", "N", 90.0)?,
            lon: angle(5, "W", "E", 180.0)?,
            speed_kn: number(7).filter(|v| *v >= 0.0),
            course: number(8)
                .filter(|v| (0.0..=360.0).contains(v))
                .map(|v| v.round() as u16),
            altitude_m: None,
        }),
        "GGA" if number(6).is_some_and(|q| q > 0.0) => Some(Fix {
            lat: angle(2, "S", "N", 90.0)?,
            lon: angle(4, "W", "E", 180.0)?,
            speed_kn: None,
            course: None,
            altitude_m: number(9),
        }),
        _ => None,
    }
}
