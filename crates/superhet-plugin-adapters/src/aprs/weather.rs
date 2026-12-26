//! APRS weather data (APRS 1.0.1 chapter 12), in positionless reports and in the comment of
//! position reports that use the weather station symbol. Values are converted to metric units;
//! fields a station marks as unknown with dots or spaces are left out.

use serde_json::{Map, Value, json};

const KMH_PER_MPH: f64 = 1.609_344;
/// Millimetres per hundredth of an inch.
const MM_PER_HUNDREDTH_INCH: f64 = 0.254;

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// One field: `None` when the bytes are dots or spaces ("unknown"), `Err` when they are not a
/// field value at all.
fn value(field: &[u8]) -> Result<Option<f64>, ()> {
    if field.iter().all(|&b| b == b'.' || b == b' ') {
        return Ok(None);
    }
    let text = std::str::from_utf8(field).map_err(|_| ())?;
    if !text
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err(());
    }
    text.parse::<f64>().map(Some).map_err(|_| ())
}

fn put(out: &mut Map<String, Value>, key: &str, value: f64) {
    out.insert(key.into(), json!(round1(value)));
}

/// Wind from the direction/speed extension (`ccc/sss`, degrees and mph) of a position report.
pub fn wind_extension(ext: &[u8], out: &mut Map<String, Value>) -> bool {
    if ext.len() < 7 || ext[3] != b'/' {
        return false;
    }
    let (Ok(direction), Ok(speed)) = (value(&ext[..3]), value(&ext[4..7])) else {
        return false;
    };
    wind(out, direction, speed);
    true
}

fn wind(out: &mut Map<String, Value>, direction: Option<f64>, speed_mph: Option<f64>) {
    if let Some(d) = direction.filter(|d| (0.0..=360.0).contains(d)) {
        out.insert("wind_dir_deg".into(), json!(d as u16));
    }
    if let Some(s) = speed_mph {
        put(out, "wind_kmh", s * KMH_PER_MPH);
    }
}

/// Read the tagged weather fields at the start of `data`; returns the number of bytes used. The
/// rest is the software / station type code and free comment.
///
/// `wind_given` is true when the wind came as data extension or compressed course/speed; an `s`
/// is then snowfall, otherwise (positionless `c...s...`) it is the wind speed.
pub fn fields(data: &[u8], wind_given: bool, out: &mut Map<String, Value>) -> usize {
    let mut at = 0;
    let mut wind_direction = None;
    let mut wind_open = false;
    while let Some(&tag) = data.get(at) {
        let width = match tag {
            b'c' | b's' | b'g' | b't' | b'r' | b'p' | b'P' | b'L' | b'l' | b'#' => 3,
            b'h' => 2,
            b'b' => 5,
            _ => break,
        };
        let Some(field) = data.get(at + 1..at + 1 + width) else {
            break;
        };
        let Ok(v) = value(field) else { break };
        // Luminosity is digits only: "l4.2V" is a comment about a battery, not a measurement.
        if matches!(tag, b'l' | b'L') && v.is_some() && !field.iter().all(u8::is_ascii_digit) {
            break;
        }
        match tag {
            b'c' if !wind_given => {
                wind_direction = v;
                wind_open = true;
                wind(out, wind_direction, None);
            }
            b'c' => break,
            b's' if wind_open => {
                wind(out, wind_direction, v);
                wind_open = false;
            }
            b's' => {
                if let Some(v) = v {
                    put(out, "snow_24h_mm", v * 25.4);
                }
            }
            _ => {
                if let Some(v) = v {
                    match tag {
                        b'g' => put(out, "gust_kmh", v * KMH_PER_MPH),
                        b't' => put(out, "temperature_c", (v - 32.0) / 1.8),
                        b'r' => put(out, "rain_1h_mm", v * MM_PER_HUNDREDTH_INCH),
                        b'p' => put(out, "rain_24h_mm", v * MM_PER_HUNDREDTH_INCH),
                        b'P' => put(out, "rain_midnight_mm", v * MM_PER_HUNDREDTH_INCH),
                        // Two digits: "00" is 100 %.
                        b'h' => put(out, "humidity_pct", if v == 0.0 { 100.0 } else { v }),
                        // Stations without a sensor send zeros; nothing outside this range is
                        // an air pressure.
                        b'b' if (5_000.0..=11_000.0).contains(&v) => {
                            put(out, "pressure_hpa", v / 10.0);
                        }
                        b'L' => put(out, "luminosity_wm2", v),
                        b'l' => put(out, "luminosity_wm2", v + 1000.0),
                        b'#' => put(out, "rain_counter", v),
                        _ => {}
                    }
                }
            }
        }
        at += 1 + width;
    }
    at
}
