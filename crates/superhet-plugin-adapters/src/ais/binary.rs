//! The application payloads of binary messages (types 6 and 8) the plugin understands. Layouts
//! after IMO SN/Circ.236 and SN.1/Circ.289 and the inland AIS standard, as tabulated in the
//! gpsd project's AIVDM description; everything else is kept as hex.

use serde_json::{Map, Value, json};

use super::payload::Bits;

const KMH_PER_KN: f64 = 1.852;

/// What an application payload says.
#[derive(Debug, Clone, PartialEq)]
pub struct Application {
    /// Short name of the payload, e.g. `weather`.
    pub name: &'static str,
    /// Object key of the event data: `met`, `inland` or `persons`.
    pub key: &'static str,
    pub value: Value,
}

fn round(value: f64, decimals: i32) -> f64 {
    let f = 10_f64.powi(decimals);
    (value * f).round() / f
}

struct Out<'a> {
    bits: &'a Bits,
    map: Map<String, Value>,
}

impl Out<'_> {
    fn set(&mut self, key: &str, value: Value) {
        self.map.insert(key.into(), value);
    }

    /// An unsigned field up to `max` (larger codes mean "not available" or are reserved),
    /// scaled and offset.
    fn num(&mut self, key: &str, at: usize, len: usize, max: u64, scale: f64, offset: f64) {
        if let Some(raw) = self.bits.u(at, len).filter(|v| *v <= max) {
            let value = round(raw as f64 * scale + offset, 2);
            self.set(key, number(value));
        }
    }

    /// A two's complement field within `min..=max` raw units.
    fn signed(&mut self, key: &str, at: usize, len: usize, min: i64, max: i64, scale: f64) {
        if let Some(raw) = self.bits.i(at, len).filter(|v| (min..=max).contains(v)) {
            self.set(key, number(round(raw as f64 * scale, 2)));
        }
    }

    fn code(&mut self, key: &str, at: usize, len: usize, texts: &[&str]) {
        let text = self
            .bits
            .u(at, len)
            .and_then(|v| usize::try_from(v).ok())
            .and_then(|v| texts.get(v));
        if let Some(text) = text {
            self.set(key, json!(text));
        }
    }
}

/// Whole numbers without a trailing `.0`.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e12 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

const TREND: [&str; 3] = ["steady", "decreasing", "increasing"];
const PRECIPITATION: [&str; 7] = [
    "reserved",
    "rain",
    "thunderstorm",
    "freezing rain",
    "mixed/ice",
    "snow",
    "reserved",
];

/// Decode the application payload of a message of `msg_type` with `dac` and `fid`, whose
/// application data starts at bit `start`. `None` for layouts the plugin does not know.
pub fn decode(bits: &Bits, msg_type: u8, start: usize, dac: u16, fid: u8) -> Option<Application> {
    let out = Out {
        bits,
        map: Map::new(),
    };
    let app = |name, key, map: Map<String, Value>| {
        Some(Application {
            name,
            key,
            value: Value::Object(map),
        })
    };
    // The layouts below have fixed places counted from the start of the message.
    match (msg_type, dac, fid) {
        (8, 1, 31) if start == 56 && bits.bit_count() >= 350 => {
            app("Weather and water data", "met", met_289(out))
        }
        (8, 1, 11) if start == 56 && bits.bit_count() >= 346 => {
            app("Weather and water data", "met", met_236(out))
        }
        (8, 200, 10) if start == 56 && bits.bit_count() >= 160 => {
            app("Inland ship data", "inland", inland_static(out))
        }
        (6, 1, 16) if bits.bit_count() == 104 => {
            let persons = bits.u(88, 13).filter(|v| (1..8191).contains(v))?;
            Some(Application {
                name: "Persons on board",
                key: "persons",
                value: json!(persons),
            })
        }
        _ => None,
    }
}

/// Position in 1/1000 minute; both or neither.
fn met_position(out: &mut Out<'_>, lon: (usize, usize), lat: (usize, usize)) {
    let degrees = |at: (usize, usize), limit: f64| {
        out.bits
            .i(at.0, at.1)
            .map(|v| v as f64 / 60_000.0)
            .filter(|v| v.abs() <= limit)
    };
    if let (Some(lon), Some(lat)) = (degrees(lon, 180.0), degrees(lat, 90.0)) {
        out.set("lon", json!(round(lon, 5)));
        out.set("lat", json!(round(lat, 5)));
    }
}

fn time_utc(out: &mut Out<'_>, at: usize) {
    let (Some(day), Some(hour), Some(minute)) = (
        out.bits.u(at, 5),
        out.bits.u(at + 5, 5),
        out.bits.u(at + 10, 6),
    ) else {
        return;
    };
    if (1..=31).contains(&day) && hour < 24 && minute < 60 {
        out.set(
            "time",
            json!(format!("day {day} {hour:02}:{minute:02} UTC")),
        );
    }
}

/// DAC 1, FI 31 (IMO SN.1/Circ.289), 360 bits.
fn met_289(mut out: Out<'_>) -> Map<String, Value> {
    met_position(&mut out, (56, 25), (81, 24));
    time_utc(&mut out, 106);
    out.num("wind_kmh", 122, 7, 126, KMH_PER_KN, 0.0);
    out.num("gust_kmh", 129, 7, 126, KMH_PER_KN, 0.0);
    out.num("wind_dir_deg", 136, 9, 359, 1.0, 0.0);
    out.num("gust_dir_deg", 145, 9, 359, 1.0, 0.0);
    out.signed("temperature_c", 154, 11, -600, 600, 0.1);
    out.num("humidity_pct", 165, 7, 100, 1.0, 0.0);
    out.signed("dew_point_c", 172, 10, -200, 500, 0.1);
    // 0 means 799 hPa or less, 402 means 1201 hPa or more.
    out.num("pressure_hpa", 182, 9, 402, 1.0, 799.0);
    out.code("pressure_trend", 191, 2, &TREND);
    out.num("visibility_km", 194, 7, 126, 0.1 * KMH_PER_KN, 0.0);
    if out.map.contains_key("visibility_km") && out.bits.u(193, 1) == Some(1) {
        out.set("visibility_greater", json!(true));
    }
    out.num("water_level_m", 201, 12, 4000, 0.01, -10.0);
    out.code("water_level_trend", 213, 2, &TREND);
    currents(
        &mut out,
        [(215, None), (232, Some(249)), (254, Some(271))],
        359,
    );
    out.num("wave_height_m", 276, 8, 251, 0.1, 0.0);
    out.num("wave_period_s", 284, 6, 60, 1.0, 0.0);
    out.num("wave_dir_deg", 290, 9, 359, 1.0, 0.0);
    out.num("swell_height_m", 299, 8, 251, 0.1, 0.0);
    out.num("swell_period_s", 307, 6, 60, 1.0, 0.0);
    out.num("swell_dir_deg", 313, 9, 359, 1.0, 0.0);
    out.num("sea_state_bf", 322, 4, 12, 1.0, 0.0);
    out.signed("water_temp_c", 326, 10, -100, 500, 0.1);
    out.code("precipitation", 336, 3, &PRECIPITATION);
    out.num("salinity_permille", 339, 9, 501, 0.1, 0.0);
    out.code("ice", 348, 2, &["no", "yes"]);
    out.map
}

/// DAC 1, FI 11 (IMO SN/Circ.236, superseded but still on air), 352 bits. Latitude comes first
/// and the signed values of FI 31 are unsigned with an offset here.
fn met_236(mut out: Out<'_>) -> Map<String, Value> {
    met_position(&mut out, (80, 25), (56, 24));
    time_utc(&mut out, 105);
    out.num("wind_kmh", 121, 7, 126, KMH_PER_KN, 0.0);
    out.num("gust_kmh", 128, 7, 126, KMH_PER_KN, 0.0);
    out.num("wind_dir_deg", 135, 9, 359, 1.0, 0.0);
    out.num("gust_dir_deg", 144, 9, 359, 1.0, 0.0);
    out.num("temperature_c", 153, 11, 1200, 0.1, -60.0);
    out.num("humidity_pct", 164, 7, 100, 1.0, 0.0);
    out.num("dew_point_c", 171, 10, 700, 0.1, -20.0);
    out.num("pressure_hpa", 181, 9, 400, 1.0, 800.0);
    out.code("pressure_trend", 190, 2, &TREND);
    out.num("visibility_km", 192, 8, 250, 0.1 * KMH_PER_KN, 0.0);
    out.num("water_level_m", 200, 9, 400, 0.1, -10.0);
    out.code("water_level_trend", 209, 2, &TREND);
    currents(
        &mut out,
        [(211, None), (228, Some(245)), (250, Some(267))],
        359,
    );
    out.num("wave_height_m", 272, 8, 250, 0.1, 0.0);
    out.num("wave_period_s", 280, 6, 60, 1.0, 0.0);
    out.num("wave_dir_deg", 286, 9, 359, 1.0, 0.0);
    out.num("swell_height_m", 295, 8, 250, 0.1, 0.0);
    out.num("swell_period_s", 303, 6, 60, 1.0, 0.0);
    out.num("swell_dir_deg", 309, 9, 359, 1.0, 0.0);
    out.num("sea_state_bf", 318, 4, 12, 1.0, 0.0);
    out.num("water_temp_c", 322, 10, 600, 0.1, -10.0);
    out.code("precipitation", 332, 3, &PRECIPITATION);
    out.num("salinity_permille", 335, 9, 500, 0.1, 0.0);
    out.code("ice", 344, 2, &["no", "yes"]);
    out.map
}

/// Up to three currents: speed (0.1 kn) at the first place, direction eight bits later, and the
/// measurement depth of the second and third (metres).
fn currents(out: &mut Out<'_>, at: [(usize, Option<usize>); 3], max_dir: u64) {
    let mut list = Vec::new();
    for (speed_at, depth_at) in at {
        let mut one = Out {
            bits: out.bits,
            map: Map::new(),
        };
        one.num("kmh", speed_at, 8, 251, 0.1 * KMH_PER_KN, 0.0);
        if !one.map.contains_key("kmh") {
            continue;
        }
        one.num("dir_deg", speed_at + 8, 9, max_dir, 1.0, 0.0);
        if let Some(depth_at) = depth_at {
            one.num("depth_m", depth_at, 5, 30, 1.0, 0.0);
        }
        list.push(Value::Object(one.map));
    }
    if !list.is_empty() {
        out.set("currents", Value::Array(list));
    }
}

/// DAC 200, FI 10: inland ship static and voyage related data, 168 bits.
fn inland_static(mut out: Out<'_>) -> Map<String, Value> {
    if let Some(eni) = out.bits.text(56, 8) {
        out.set("eni", json!(eni));
    }
    // 0 is the "not available" default of the three measures.
    for (key, at, len, scale) in [
        ("length_m", 104, 13, 0.1),
        ("beam_m", 117, 10, 0.1),
        ("draught_m", 144, 11, 0.01),
    ] {
        if let Some(raw) = out.bits.u(at, len).filter(|v| *v > 0) {
            out.set(key, number(round(raw as f64 * scale, 2)));
        }
    }
    if let Some(code) = out.bits.u(127, 14).filter(|v| *v > 0) {
        out.set("eri_type", json!(code));
        if let Some(text) = eri_text(code) {
            out.set("eri_type_text", json!(text));
        }
    }
    out.code(
        "hazard",
        141,
        3,
        &[
            "No blue cones",
            "1 blue cone",
            "2 blue cones",
            "3 blue cones",
            "B flag",
        ],
    );
    // The Inland AIS standard (Commission Implementing Regulation (EU) 2019/838, earlier
    // 415/2007, and CESNI): 1 = loaded, 2 = unloaded. gpsd's table has them the other way round.
    match out.bits.u(155, 2) {
        Some(1) => out.set("load", json!("Loaded")),
        Some(2) => out.set("load", json!("Unloaded")),
        _ => {}
    }
    out.map
}

/// ERI ship and combination types.
fn eri_text(code: u64) -> Option<&'static str> {
    Some(match code {
        8000 => "Vessel, type unknown",
        8010 => "Motor freighter",
        8020 => "Motor tanker",
        8021 => "Motor tanker, liquid cargo, type N",
        8022 => "Motor tanker, liquid cargo, type C",
        8023 => "Motor tanker, dry cargo as if liquid",
        8030 => "Container vessel",
        8040 => "Gas tanker",
        8050 => "Motor freighter, tug",
        8060 => "Motor tanker, tug",
        8070 => "Motor freighter with ships alongside",
        8080 => "Motor freighter with tanker",
        8090 => "Motor freighter pushing freighters",
        8100 => "Motor freighter pushing a tank ship",
        8110 => "Tug, freighter",
        8120 => "Tug, tanker",
        8130 => "Tug freighter, coupled",
        8140 => "Tug, freighter/tanker, coupled",
        8150 => "Freight barge",
        8160 => "Tank barge",
        8161 => "Tank barge, liquid cargo, type N",
        8162 => "Tank barge, liquid cargo, type C",
        8163 => "Tank barge, dry cargo as if liquid",
        8170 => "Freight barge with containers",
        8180 => "Tank barge, gas",
        8210..=8290 => "Pushtow, cargo barges",
        8310..=8370 => "Pushtow, tank or gas barges",
        _ => return None,
    })
}
