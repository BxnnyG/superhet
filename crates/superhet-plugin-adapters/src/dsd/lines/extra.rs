//! Everything `dsd-fme` prints besides syncs and link control: data transfers, positions, trunking
//! signalling and errors.

use super::{
    DataHeader, Detail, Grant, Line, Lsn, Neighbour, Position, Site, after, number, slot_of, small,
    value_after, word_at,
};

/// The models of a Tier III system, as they start a neighbour's system code line.
const MODELS: [&str; 4] = ["tiny;", "small;", "large;", "huge;"];

/// `Some(None)`: the line is understood and says nothing to keep.
#[allow(clippy::option_option)]
pub(super) fn parse(line: &str, lower: &str) -> Option<Option<Line>> {
    if lower.starts_with("ambe ") {
        return Some(voice_error(lower));
    }
    // Payload dumps and late entry chatter.
    if lower.starts_with("dmr pdu payload") || lower.starts_with("sb:") {
        return Some(None);
    }
    if let Some(found) = address(lower) {
        return Some(Some(found));
    }
    if (lower.starts_with("slot ") && lower.contains("data header -"))
        || lower.starts_with("data call header")
        || lower.starts_with("sd data call header")
    {
        return Some(Some(Line::Data(data_header(lower))));
    }
    if (lower.starts_with("slot ") && lower.contains("encrypted pdu"))
        || lower.starts_with("pdu alg:")
    {
        return Some(Some(Line::DataEncrypted));
    }
    if lower.starts_with("preamble csbk") {
        return Some(preamble(lower));
    }
    let title = [
        "private ",
        "talkgroup ",
        "broadcast ",
        "duplex ",
        "connect plus ",
        "mfid",
    ];
    if (lower.contains("channel grant") && title.iter().any(|t| lower.starts_with(t)))
        || lower.starts_with("lpcn:")
    {
        return Some(grant(lower));
    }
    if let Some(found) = system(line, lower) {
        return Some(found);
    }
    if let Some(found) = position(lower) {
        return Some(found);
    }
    if let Some(found) = detail(lower) {
        return Some(Some(Line::Detail(found)));
    }
    let failed = [
        "fec err",
        "crc err",
        "crc32 err",
        "crc16 err",
        "emb err",
        "checksum err",
        "irrecoverable errors",
    ]
    .iter()
    .any(|mark| lower.contains(mark));
    failed.then_some(Some(Line::Error))
}

/// `AMBE 0123456789ABCD err = [1] [2]`: errors in the first code word and in the whole frame.
fn voice_error(lower: &str) -> Option<Line> {
    let total = lower.rsplit('[').next()?.split(']').next()?;
    total
        .trim()
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .map(Line::VoiceError)
}

fn address(lower: &str) -> Option<Line> {
    for (key, source) in [
        ("src(24):", true),
        ("dst(24):", false),
        ("src(mnis):", true),
        ("dst(mnis):", false),
    ] {
        if let Some(rest) = lower.strip_prefix(key) {
            let id = digits(rest.trim_start()).parse().ok()?;
            return Some(Line::Address { source, id });
        }
    }
    None
}

fn digits(text: &str) -> String {
    text.chars().take_while(char::is_ascii_digit).collect()
}

fn data_header(lower: &str) -> DataHeader {
    let delivery = [
        ("unconfirmed delivery", "unconfirmed"),
        ("confirmed delivery", "confirmed"),
        ("response packet", "response"),
        ("short data", "short"),
        ("sd data call header", "short"),
        ("unified data transport", "udt"),
    ]
    .iter()
    .find_map(|(mark, name)| lower.contains(mark).then_some(*name))
    .unwrap_or("other");
    DataHeader {
        slot: slot_of(lower),
        src: number(lower, &["source"]),
        dst: number(lower, &["target"]),
        group: if lower.contains("- group -") {
            Some(true)
        } else if lower.contains("- indiv -") {
            Some(false)
        } else {
            None
        },
        delivery,
        text: None,
    }
}

fn preamble(lower: &str) -> Option<Line> {
    Some(Line::Preamble {
        data: word_at(lower, "data").is_some(),
        group: word_at(lower, "group").is_some(),
        src: number(lower, &["source"])?,
        dst: number(lower, &["target"])?,
    })
}

fn grant(lower: &str) -> Option<Line> {
    let dst = number(lower, &["target"]);
    // A broadcast is addressed to a talkgroup.
    let group = if ["talkgroup", "group ", "broadcast"]
        .iter()
        .any(|word| lower.contains(word))
    {
        Some(true)
    } else if lower.contains("private") {
        Some(false)
    } else {
        None
    };
    let data = lower.contains("data channel grant");
    if dst.is_none() {
        // The title of a Tier III grant; the numbers follow on the next line.
        return lower.contains("_grant").then_some(Line::GrantKind {
            group: group == Some(true),
            data,
        });
    }
    Some(Line::Grant(Grant {
        lcn: number(lower, &["lpcn", "lcn"]),
        ts: small(lower, &["ts"], 2),
        src: number(lower, &["source"]),
        dst,
        group,
        data,
        emergency: word_at(lower, "emergency").is_some(),
    }))
}

/// `Net ID: 3; Site ID: 1.1;`
fn site_number(lower: &str) -> Option<String> {
    let value: String = after(lower, "site id")?
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (!value.is_empty()).then_some(value)
}

fn system(line: &str, lower: &str) -> Option<Option<Line>> {
    if lower
        .split(':')
        .next()
        .is_some_and(|first| first.ends_with("_sys_parms") && !first.contains(' '))
    {
        return Some(Some(Line::Site(Site {
            system: "tier3",
            model: after(lower, "_sys_parms")
                .and_then(|v| v.split(';').next())
                .map(str::to_owned),
            net: number(lower, &["net id"]),
            site: site_number(lower),
            syscode: after(lower, "sys:")
                .map(|v| v.chars().take_while(char::is_ascii_hexdigit).collect())
                .map(|v: String| v.to_ascii_uppercase()),
            rest_lsn: None,
        })));
    }
    if MODELS.iter().any(|m| lower.starts_with(m)) && lower.contains("net id") {
        return Some(site_number(lower).map(|site| {
            Line::Neighbours(vec![Neighbour {
                system: "tier3",
                net: number(lower, &["net id"]),
                site,
                rest_lsn: None,
            }])
        }));
    }
    if lower.starts_with("capacity plus channel status") {
        return Some(Some(Line::Site(Site {
            system: "capacity-plus",
            rest_lsn: small(lower, &["rest lsn"], 31),
            ..Site::default()
        })));
    }
    if let Some(rest) = lower.strip_prefix("slco connect plus ")
        && rest.contains("channel - net id:")
    {
        return Some(Some(Line::Site(Site {
            system: "connect-plus",
            net: number(rest, &["net id"]),
            site: number(rest, &["site id"]).map(|n| n.to_string()),
            ..Site::default()
        })));
    }
    if let Some(rest) = lower.strip_prefix("slco capacity plus site:") {
        return Some(Some(Line::Site(Site {
            system: "capacity-plus",
            site: first_word(rest),
            rest_lsn: small(rest, &["rest lsn"], 31),
            ..Site::default()
        })));
    }
    if lower.starts_with("hytera xpt site status") {
        return Some(Some(Line::Site(Site {
            system: "xpt",
            ..Site::default()
        })));
    }
    if lower.starts_with("bank one ") || lower.starts_with("bank two ") {
        return Some(private_bank(lower));
    }
    if lower.starts_with("capacity plus adjacent") {
        return Some(None);
    }
    if lower.starts_with("site:") && lower.contains("rest:") {
        let list = lower
            .split("site:")
            .skip(1)
            .filter_map(|part| {
                let site = digits(part.trim_start());
                (!site.is_empty()).then(|| Neighbour {
                    system: "capacity-plus",
                    net: None,
                    site,
                    rest_lsn: small(part, &["rest"], 31),
                })
            })
            .collect();
        return Some(Some(Line::Neighbours(list)));
    }
    let own = lower.starts_with("location information -");
    if own || lower.starts_with("adjacent information -") {
        return Some(nxdn_location(lower, own));
    }
    if let Some(rest) = lower.strip_prefix("connect plus adjacent sites:") {
        let list = rest
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .map(|site| Neighbour {
                system: "connect-plus",
                net: None,
                site: site.to_owned(),
                rest_lsn: None,
            })
            .collect();
        return Some(Some(Line::Neighbours(list)));
    }
    if line.starts_with("LSN ") {
        return Some(lsns(lower));
    }
    None
}

/// `LSN 01:  9001;  LSN 02: Idle;`
fn lsns(lower: &str) -> Option<Line> {
    let list: Vec<Lsn> = lower
        .split("lsn ")
        .filter_map(|part| {
            let (lsn, rest) = part.split_once(':')?;
            let lsn = lsn.trim().parse().ok()?;
            let value = rest.split(';').next()?.trim();
            let (usage, id) = match value {
                "idle" => ("idle", None),
                "rest" => ("rest", None),
                "group" => ("group", None),
                "p||d" => ("private", None),
                // A number is a busy slot; the tool does not say of which kind.
                other => ("busy", Some(other.parse().ok()?)),
            };
            Some(Lsn { lsn, usage, id })
        })
        .collect();
    (!list.is_empty()).then_some(Line::Lsns(list))
}

/// `Bank One F80 Private or Data Call(s) -  LSN 02: TGT 1234;`: the lines that say which of the
/// busy slots are not group calls. The second bank numbers its slots from 1 again.
fn private_bank(lower: &str) -> Option<Line> {
    let above = if lower.starts_with("bank two ") { 8 } else { 0 };
    let list: Vec<Lsn> = lower
        .split("lsn ")
        .skip(1)
        .filter_map(|part| {
            let (lsn, rest) = part.split_once(':')?;
            Some(Lsn {
                lsn: lsn.trim().parse::<u8>().ok()?.checked_add(above)?,
                usage: "private",
                id: number(rest, &["tgt"]),
            })
        })
        .collect();
    (!list.is_empty()).then_some(Line::Lsns(list))
}

/// The pair `(52.51630, 13.37770)` of signed degrees.
fn pair(lower: &str) -> Option<(f64, f64)> {
    lower.split('(').skip(1).find_map(|part| {
        let (inner, _) = part.split_once(')')?;
        let (lat, lon) = inner.split_once(',')?;
        let value = |v: &str| v.trim().trim_end_matches('°').parse::<f64>().ok();
        Some((value(lat)?, value(lon)?))
    })
}

/// `GPS: 48.1°N, 11.5°E`
fn hemispheres(lower: &str) -> Option<(f64, f64)> {
    let rest = after(lower, "gps")?;
    let mut parts = rest.split([',', ';']);
    let mut value = |negative: char, positive: char| {
        let part = parts.next()?.trim();
        let sign = match part.chars().last()? {
            c if c == negative => -1.0,
            c if c == positive => 1.0,
            _ => return None,
        };
        let number = part[..part.len() - 1].trim().trim_end_matches('°');
        number.parse::<f64>().ok().map(|v| v * sign)
    };
    Some((value('s', 'n')?, value('w', 'e')?))
}

fn position(lower: &str) -> Option<Option<Line>> {
    let ours = [
        "lat:",
        "embedded gps:",
        "gps",
        "usbd ",
        "src(hash)",
        "location information protocol",
        "nmea",
        "mnis locn",
        "lip ",
        "slot ",
    ];
    if !ours.iter().any(|start| lower.starts_with(start)) {
        return None;
    }
    let coordinates = lower.contains("lat:") && lower.contains("lon:");
    let locn = lower.starts_with("nmea / locn");
    let gps = lower.contains("gps:") && lower.contains('°');
    if !coordinates && !locn && !gps {
        return None;
    }
    let Some((lat, lon)) = pair(lower).or_else(|| hemispheres(lower)) else {
        return Some(None);
    };
    // Nobody is at 0/0: a radio without a fix.
    if !(lat.abs() <= 90.0 && lon.abs() <= 180.0) || (lat == 0.0 && lon == 0.0) {
        return Some(None);
    }
    let source = if lower.contains("embedded gps") {
        "embedded"
    } else if lower.contains("src(hash)") || lower.contains("location information protocol") {
        "lip"
    } else if locn {
        "locn"
    } else if coordinates {
        "lrrp"
    } else {
        "gps"
    };
    Some(Some(Line::Position(Position {
        lat,
        lon,
        source,
        id: value_after(lower, &["source"]).and_then(|v| digits(v).parse().ok()),
        speed_kmh: after(lower, "spd:").and_then(|v| digits(v).parse::<u32>().ok().map(f64::from)),
        course_deg: after(lower, "dir:").and_then(|v| digits(v).parse().ok()),
        accuracy_m: None,
        altitude_m: None,
    })))
}

/// The lines that follow a position.
fn detail(lower: &str) -> Option<Detail> {
    if let Some(rest) = lower.strip_prefix("position error: less than") {
        return digits(rest.trim_start()).parse().ok().map(Detail::Accuracy);
    }
    if let Some(rest) = lower.strip_prefix("speed:") {
        // "1.0000 m/s 3.6000 km/h 2.2369 mph"
        let before = rest.split("km/h").next()?;
        return before
            .split_whitespace()
            .last()?
            .parse()
            .ok()
            .map(Detail::Speed);
    }
    if let Some(rest) = lower.strip_prefix("track:") {
        return digits(rest.trim_start()).parse().ok().map(Detail::Course);
    }
    lower
        .strip_prefix("altitude:")
        .and_then(|rest| digits(rest.trim_start()).parse().ok())
        .map(Detail::Altitude)
}

/// NXDN trunking: `Location Information - Cat: Local - Sys Code: 12 - Site Code 3`, and the same
/// for an adjacent site.
fn nxdn_location(lower: &str, own: bool) -> Option<Line> {
    let syscode = value_after(lower, &["sys code:"]).and_then(first_word)?;
    let site = value_after(lower, &["site code"]).and_then(first_word)?;
    Some(if own {
        Line::Site(Site {
            system: "nxdn",
            syscode: Some(syscode),
            site: Some(site),
            ..Site::default()
        })
    } else {
        Line::Neighbours(vec![Neighbour {
            system: "nxdn",
            net: None,
            site,
            rest_lsn: None,
        }])
    })
}

fn first_word(rest: &str) -> Option<String> {
    rest.split_whitespace().next().map(str::to_owned)
}
