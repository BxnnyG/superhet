//! What `dsd-fme` prints on stderr, as far as the call tracker needs it.
//!
//! `dsd-fme` has no machine-readable output: it writes a human-oriented, ANSI-coloured status log.
//! This parser therefore looks for keywords and `KEY=value` / `Key: value` pairs instead of
//! matching one fixed layout, so small differences between releases do not break it:
//!
//! ```text
//! Sync: +DMR  [SLOT1]  slot2  | Color Code=01 | VC6
//!  SLOT 1 TGT=9001 SRC=1200001 Group Call
//! Sync: +DMR  [slot1]  slot2  | Color Code=01 | TLC
//!  SLOT 1 TGT=9001 SRC=1200001 Group Call
//! Sync: +NXDN96 ... RAN=01
//!  NXDN VCALL Group Source: 20017 Target: 100 RAN: 1
//!  Slot 1 TLC
//! ```
//!
//! Everything else (data bursts, other protocols, banners) is ignored. The DMR layout is taken
//! from logs of a real `dsd-fme`; NXDN and dPMR are still written by hand after its sources, see
//! `docs/plugins-dsd.md`, "Not verified".

mod extra;

/// Characters kept of a text message.
const MAX_TEXT: usize = 512;

/// The digital voice protocols this plugin follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protocol {
    #[default]
    Dmr,
    Dpmr,
    Nxdn,
}

impl Protocol {
    /// Name used in events and the configuration.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Dmr => "dmr",
            Self::Dpmr => "dpmr",
            Self::Nxdn => "nxdn",
        }
    }
}

/// What a DMR burst carries, from the last column of its sync line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Burst {
    Voice,
    /// Voice header or privacy header.
    Header,
    Terminator,
    Idle,
    /// Control signalling (CSBK, MBC).
    Control,
    /// A data header or a data block.
    Data,
    #[default]
    Other,
}

/// A `Sync:` line: the decoder locked onto a frame of this protocol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sync {
    pub protocol: Protocol,
    /// The burst carries voice (as opposed to data or control).
    pub voice: bool,
    /// The burst is a terminator: the transmission in this slot is over. The link control line
    /// that follows repeats who it was.
    pub terminator: bool,
    pub burst: Burst,
    /// DMR time slot of the burst, when the line marks one (`[SLOT1]`).
    pub slot: Option<u8>,
    /// DMR / dPMR colour code.
    pub cc: Option<u8>,
    /// NXDN radio access number.
    pub ran: Option<u8>,
    /// Some(true): a repeater with two slots; Some(false): one radio (direct or simplex).
    pub repeater: Option<bool>,
    /// The burst did not decode cleanly.
    pub error: bool,
}

/// What a link-control or call line says about a call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallInfo {
    pub protocol: Option<Protocol>,
    /// DMR time slot (1 or 2).
    pub slot: Option<u8>,
    pub src: Option<u32>,
    /// Target: a talkgroup for group calls, a radio ID for private calls.
    pub dst: Option<u32>,
    pub group: Option<bool>,
    /// Some(true/false) when the line says whether the call is encrypted.
    pub encrypted: Option<bool>,
    /// Algorithm identifier as printed (`0x21`, `AES256`).
    pub algorithm: Option<String>,
    /// Key **identifier** of the privacy header, never a key.
    pub key_id: Option<u8>,
    pub cc: Option<u8>,
    pub ran: Option<u8>,
    pub emergency: bool,
    pub broadcast: bool,
    /// Open voice channel mode.
    pub ovcm: bool,
    /// Priority level 1 to 3.
    pub priority: Option<u8>,
    /// Manufacturer feature set (FID) of the link control.
    pub fid: Option<u8>,
    /// Capacity Plus: the rest channel named along with the call.
    pub rest_lsn: Option<u8>,
}

/// A position as a line of the log gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
    /// `embedded` (link control), `lip`, `lrrp`, `locn` or `gps`.
    pub source: &'static str,
    /// Radio ID named by the line itself.
    pub id: Option<u32>,
    pub speed_kmh: Option<f64>,
    pub course_deg: Option<u16>,
    pub accuracy_m: Option<u32>,
    pub altitude_m: Option<u32>,
}

/// A further fact about the position of the line before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detail {
    Speed(f64),
    Course(u16),
    Accuracy(u32),
    Altitude(u32),
}

/// A data transfer announced by its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataHeader {
    pub slot: Option<u8>,
    pub src: Option<u32>,
    pub dst: Option<u32>,
    pub group: Option<bool>,
    /// `unconfirmed`, `confirmed`, `response`, `short`, `udt` or `other`.
    pub delivery: &'static str,
    /// Text carried in the header line itself (Unified Data Transport).
    pub text: Option<String>,
}

/// A channel grant of a trunked system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grant {
    /// Logical channel number.
    pub lcn: Option<u32>,
    /// Timeslot of that channel.
    pub ts: Option<u8>,
    pub src: Option<u32>,
    pub dst: Option<u32>,
    pub group: Option<bool>,
    pub data: bool,
    pub emergency: bool,
}

/// What a system says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Site {
    /// `tier3`, `capacity-plus`, `connect-plus` or `xpt`.
    pub system: &'static str,
    /// Tier III model: tiny, small, large or huge.
    pub model: Option<String>,
    pub net: Option<u32>,
    /// Site number as printed (`3` or `1.2`).
    pub site: Option<String>,
    pub syscode: Option<String>,
    pub rest_lsn: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Neighbour {
    pub system: &'static str,
    pub net: Option<u32>,
    pub site: String,
    pub rest_lsn: Option<u8>,
}

/// State of a logical slot of a Capacity Plus system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lsn {
    pub lsn: u8,
    /// `group`, `private`, `idle` or `rest`.
    pub usage: &'static str,
    pub id: Option<u32>,
}

/// One interesting line.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Sync(Sync),
    Call(CallInfo),
    /// A terminator: the transmission ended (DMR terminator LC, NXDN TX release, ...).
    End {
        slot: Option<u8>,
    },
    /// Talker alias, possibly partial: characters not received yet are blanks.
    Alias {
        slot: Option<u8>,
        text: String,
    },
    Position(Position),
    Detail(Detail),
    /// A text message.
    Text(String),
    /// IP address of the transfer: the radio ID it stands for.
    Address {
        source: bool,
        id: u32,
    },
    Data(DataHeader),
    /// The data of this transfer is encrypted.
    DataEncrypted,
    /// `Preamble CSBK`: more control or data blocks follow between these two.
    Preamble {
        data: bool,
        group: bool,
        src: u32,
        dst: u32,
    },
    /// The line before a Tier III grant: what kind it is.
    GrantKind {
        group: bool,
        data: bool,
    },
    Grant(Grant),
    Site(Site),
    Neighbours(Vec<Neighbour>),
    Lsns(Vec<Lsn>),
    /// A block that failed its check (FEC or CRC).
    Error,
    /// Bits the vocoder frame FEC had to correct or could not.
    VoiceError(u32),
}

/// Remove ANSI escape sequences (`dsd-fme` colours its log) and surrounding blanks.
#[must_use]
pub fn clean(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // Parameters and intermediates, then one final byte in @..~.
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        if !c.is_control() && !is_format(c) || c == '\t' {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// Characters that reorder or hide text: a sender must not be able to disguise what it wrote.
fn is_format(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// The line without the `12:00:00 ` the tool puts before some.
fn untimed(line: &str) -> &str {
    match line.as_bytes() {
        [a, b, b':', c, d, b':', e, f, b' ', ..]
            if [a, b, c, d, e, f].iter().all(|x| x.is_ascii_digit()) =>
        {
            line[9..].trim_start()
        }
        _ => line,
    }
}

/// Parse one line of `dsd-fme`'s log; `None` for everything the plugin does not care about.
#[must_use]
pub fn parse_line(raw: &str) -> Option<Line> {
    // Every pattern is anchored at the start of the line: what stations send (texts, aliases)
    // follows a prefix the tool writes, and is taken first.
    let cleaned = clean(raw);
    let line = untimed(&cleaned);
    if line.is_empty() {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    // Lines with key material are never looked at (no keys are given to the tool).
    if lower.starts_with("key:") || lower.starts_with("key ") {
        return None;
    }
    if let Some(rest) = lower.strip_prefix("sync:") {
        return parse_sync(rest).map(Line::Sync);
    }
    if let Some(found) = parse_udt(line, &lower) {
        return Some(found);
    }
    if let Some(found) = parse_text(line, &lower) {
        return found;
    }
    if let Some(found) = parse_alias(line, &lower) {
        return Some(found);
    }
    // Other lines that quote a station; nothing in them may be read as signalling.
    if ["alias", "text:", "message:"]
        .iter()
        .any(|mark| lower.contains(mark))
    {
        return None;
    }
    if let Some(found) = extra::parse(line, &lower) {
        return found;
    }
    let slot = slot_of(&lower);
    if starts_with_any(&lower, TERMINATOR_STARTS) && is_terminator(&lower) {
        return Some(Line::End { slot });
    }
    if !starts_with_any(&lower, CALL_STARTS) {
        return None;
    }
    parse_call(line, &lower, slot).map(Line::Call)
}

const TERMINATOR_STARTS: &[&str] = &[
    "slot ",
    "nxdn",
    "dpmr",
    "vcall",
    "tx_rel",
    "tx release",
    "terminator",
    "call end",
    "end of",
];

/// How link control and call lines begin.
const CALL_STARTS: &[&str] = &[
    "slot ",
    "vcall",
    "nxdn",
    "dpmr",
    "dmr ",
    "tg=",
    "src=",
    "tgt=",
    "emergency",
    "visitor",
    "priority paging",
    "group",
    "broadcast",
    "individual",
    "private",
    "unit",
    "unknown",
    "reserved",
    "session",
    "conference",
    "alg",
    "pi ",
    "svc",
    "enc",
    "aes",
    "des",
    "scrambler",
];

fn starts_with_any(lower: &str, starts: &[&str]) -> bool {
    starts.iter().any(|start| lower.starts_with(start))
}

/// `Slot 1 - SRC: 1; TGT: 2; UDT ISO8 Text: hello`: the header of a Unified Data Transport and
/// what it carried, on one line.
fn parse_udt(line: &str, lower: &str) -> Option<Line> {
    let rest = lower.strip_prefix("slot ")?;
    let (head, what) = rest.split_once("; udt ")?;
    let (slot, ids) = head.split_once(" - src: ")?;
    let (src, dst) = ids.split_once("; tgt: ")?;
    let text = ["iso7 text:", "iso8 text:", "utf16 text:"]
        .iter()
        .find_map(|key| what.find(key).map(|at| at + key.len()))
        .and_then(|at| message(&line[line.len() - what.len() + at..]));
    let slot = slot.parse().ok().filter(|n| (1..=2).contains(n))?;
    Some(Line::Data(DataHeader {
        slot: Some(slot),
        src: Some(src.trim().parse().ok()?),
        dst: Some(dst.trim().parse().ok()?),
        group: None,
        delivery: "udt",
        text,
    }))
}

/// A received text without the padding (printed as "_"), `None` when nothing is left.
fn message(raw: &str) -> Option<String> {
    let text: String = raw
        .trim_matches(|c: char| c == '_' || c.is_whitespace())
        .chars()
        .take(MAX_TEXT)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// `Talker Alias: name`. DMR numbers the slot from 0 in its block lines and from 1 elsewhere.
fn parse_alias(line: &str, lower: &str) -> Option<Line> {
    let (before, _) = lower.split_once("talker alias: ")?;
    // Only the tool's own words may stand before it.
    let ours = before.is_empty()
        || before == "tait "
        || before.strip_prefix("slot ").is_some_and(|rest| {
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            rest == " tait "
                || (rest.starts_with(" - talker alias block num: ")
                    && rest.ends_with("; valid block; "))
        });
    if !ours {
        return None;
    }
    let text: String = line[before.len() + "talker alias: ".len()..]
        .chars()
        .take(MAX_TEXT)
        .collect();
    if text.trim().is_empty() {
        return None;
    }
    let slot = if lower.contains("block num") {
        lower
            .strip_prefix("slot ")
            .and_then(|r| r.chars().next())
            .and_then(|c| c.to_digit(10))
            .filter(|n| *n <= 1)
            .map(|n| n as u8 + 1)
    } else {
        slot_of(lower)
    };
    Some(Line::Alias { slot, text })
}

/// `Text: ...` in one of the forms the tool prints. `Some(None)`: a text line with nothing in it.
fn parse_text(line: &str, lower: &str) -> Option<Option<Line>> {
    let start = [
        "utf8 text:",
        "utf16 text:",
        "iso7 text:",
        "iso8 text:",
        "text:",
    ]
    .iter()
    .find_map(|key| lower.starts_with(key).then_some(key.len()))
    // The vendor text service in payload mode: `Len: 014; ??: 00..; Text: ...`.
    .or_else(|| {
        let at = lower.find("; text:")?;
        (lower.starts_with("len: ") && lower[..at].contains("??:")).then_some(at + 7)
    })?;
    Some(message(&line[start..]).map(Line::Text))
}

fn parse_sync(lower: &str) -> Option<Sync> {
    let protocol = protocol_of(lower)?;
    let error = lower.contains(" err");
    let last = lower.rsplit('|').next().map_or("", str::trim);
    let burst = if protocol != Protocol::Dmr {
        if lower.contains("voice") {
            Burst::Voice
        } else {
            Burst::Other
        }
    } else if word_at(lower, "tlc").is_some() {
        Burst::Terminator
    } else if error {
        Burst::Other
    } else if lower.split('|').any(is_voice_burst) {
        Burst::Voice
    } else {
        match last {
            "vlc" | "pi" => Burst::Header,
            "idle" => Burst::Idle,
            "csbk" | "mbch" | "mbcc" => Burst::Control,
            "data" | "r12u" | "r12c" | "r34u" | "r34c" | "r_1u" | "r_1c" | "udtc" | "udtu"
            | "usbd" => Burst::Data,
            _ if !lower.contains("data") && lower.contains("voice") => Burst::Voice,
            _ => Burst::Other,
        }
    };
    let repeater = if lower.contains("ms/dm") || lower.contains("ms mode") {
        Some(false)
    } else if lower.contains("slot1") || lower.contains("bs ") {
        Some(true)
    } else {
        None
    };
    Some(Sync {
        protocol,
        voice: burst == Burst::Voice,
        terminator: burst == Burst::Terminator && protocol == Protocol::Dmr,
        burst,
        slot: ["[slot1]", "[slot2]"]
            .iter()
            .zip(1..)
            .find_map(|(mark, slot)| lower.contains(mark).then_some(slot)),
        cc: small(lower, &["color code", "colour code", "cc"], 15),
        ran: small(lower, &["ran"], 63),
        repeater: repeater.filter(|_| protocol == Protocol::Dmr),
        error,
    })
}

/// The burst column of a DMR voice burst: `VC1` to `VC6`, with `*` when it had the voice sync, or
/// `VC*` on a simplex channel.
fn is_voice_burst(column: &str) -> bool {
    column
        .trim()
        .strip_prefix("vc")
        .is_some_and(|rest| matches!(rest.as_bytes(), [b'1'..=b'6' | b'*'] | [b'1'..=b'6', b'*']))
}

/// The protocol a line talks about, from the first protocol name in it.
fn protocol_of(lower: &str) -> Option<Protocol> {
    [
        ("dmr", Protocol::Dmr),
        ("dpmr", Protocol::Dpmr),
        ("nxdn", Protocol::Nxdn),
    ]
    .into_iter()
    .filter_map(|(name, protocol)| word_at(lower, name).map(|at| (at, protocol)))
    .min_by_key(|(at, _)| *at)
    .map(|(_, protocol)| protocol)
}

/// Position of `name` as the start of a word (`nxdn96` counts as `nxdn`; `dmrla` does not count
/// as `dmr`).
fn word_at(lower: &str, name: &str) -> Option<usize> {
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let at = from + found;
        let before_ok = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let end = at + name.len();
        let after = bytes.get(end).copied();
        // "nxdn48", "nxdn96" and "dmr" followed by a blank, "|" or the end are fine; "dmrla" and
        // "dmrx" are other words.
        let after_ok = match after {
            None => true,
            Some(b) => !b.is_ascii_alphabetic(),
        };
        if before_ok && after_ok {
            return Some(at);
        }
        from = at + name.len();
    }
    None
}

fn is_terminator(lower: &str) -> bool {
    // A "Data Terminator" closes a data transfer, not a call.
    if lower.contains("data terminator") {
        return false;
    }
    word_at(lower, "tlc").is_some()
        || lower.contains("terminator")
        || lower.contains("tx_rel")
        || lower.contains("tx release")
        || lower.contains("call end")
        || lower.contains("end of call")
        || lower.contains("end of transmission")
}

fn slot_of(lower: &str) -> Option<u8> {
    let at = word_at(lower, "slot")?;
    let rest = lower[at + 4..].trim_start_matches([' ', ':', '=']);
    match rest.as_bytes().first() {
        Some(b'1') => Some(1),
        Some(b'2') => Some(2),
        _ => None,
    }
}

fn parse_call(line: &str, lower: &str, slot: Option<u8>) -> Option<CallInfo> {
    // "Source: / Target:" also appears in control signalling and data headers, which `extra`
    // has taken or which say so here; `Src=` / `TGT=` are link control and call lines.
    let signalling = [
        "header",
        "preamble",
        "grant",
        "assignment",
        "data call",
        "reason:",
        "response",
        "service:",
        "lrrp",
        "src(hash)",
        "ahoy",
    ]
    .iter()
    .any(|word| lower.contains(word));
    let (mut src, mut dst) = (None, None);
    let talk = lower.contains("tgt=")
        || lower.contains("src=")
        || lower.contains("vcall")
        || word_at(lower, "voice").is_some()
        || word_at(lower, "slot").is_some();
    if talk && !signalling {
        src = number(lower, &["src", "source"]);
        dst = number(
            lower,
            &["tgt", "target", "tg", "dst", "dest", "destination"],
        );
    }
    let flco = hex(lower, &["flco"]);
    let group = if word_at(lower, "group").is_some() {
        Some(true)
    } else if word_at(lower, "private").is_some()
        || word_at(lower, "individual").is_some()
        || lower.contains("unit-to-unit")
    {
        Some(false)
    } else {
        // Link control opcodes 0 (group voice) and 3 (unit to unit voice).
        flco.and_then(|f| match f {
            0x00 => Some(true),
            0x03 => Some(false),
            _ => None,
        })
    };
    let (encrypted, algorithm) = encryption(line, lower);
    if src.is_none() && dst.is_none() && encrypted.is_none() {
        return None;
    }
    // Encryption-only lines are only meaningful in the context of a call (a slot or an
    // algorithm), not any line that happens to say "encrypted".
    if src.is_none() && dst.is_none() && slot.is_none() && algorithm.is_none() {
        return None;
    }
    let svc = hex(lower, &["svc"]).unwrap_or(0);
    let named = src.is_some() || dst.is_some();
    let flag = |word: &str, bit: u32| named && (word_at(lower, word).is_some() || svc & bit != 0);
    Some(CallInfo {
        protocol: protocol_of(lower),
        slot,
        src,
        dst,
        group,
        encrypted,
        algorithm,
        key_id: after(lower, "key id").and_then(|v| {
            let v = v.strip_prefix("0x").unwrap_or(v);
            u8::from_str_radix(&hex_digits(v), 16).ok()
        }),
        cc: small(lower, &["color code", "colour code", "cc"], 15),
        ran: small(lower, &["ran"], 63),
        emergency: flag("emergency", 0x80),
        broadcast: flag("broadcast", 0x08),
        ovcm: flag("ovcm", 0x04),
        priority: named
            .then(|| small(lower, &["priority"], 3).or(u8::try_from(svc & 3).ok()))
            .flatten()
            .filter(|p| *p > 0),
        fid: hex(lower, &["fid"]).and_then(|v| u8::try_from(v).ok()),
        rest_lsn: small(lower, &["rest lsn"], 31),
    })
}

/// The text after `key` and its separators.
fn after<'a>(lower: &'a str, key: &str) -> Option<&'a str> {
    let at = lower.find(key)?;
    Some(lower[at + key.len()..].trim_start_matches([' ', ':', ';', '=']))
}

fn hex_digits(text: &str) -> String {
    text.chars().take_while(char::is_ascii_hexdigit).collect()
}

/// Whether the line says the call is encrypted, and with which algorithm.
fn encryption(line: &str, lower: &str) -> (Option<bool>, Option<String>) {
    let mut algorithm = None;
    let mut encrypted = None;
    if let Some(at) = word_at(lower, "alg") {
        // "ALG ID: 0x21", "ALG: AES256", "ALG=0x00"
        let rest = lower[at + 3..].trim_start();
        let rest = rest.strip_prefix("id").map_or(rest, str::trim_start);
        let rest = rest.trim_start_matches([':', '=', ' ']);
        let token: String = line[line.len() - rest.len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        if !token.is_empty() {
            let digits = token
                .strip_prefix("0x")
                .or_else(|| token.strip_prefix("0X"));
            let clear = match digits {
                Some(hex) => u32::from_str_radix(hex, 16).is_ok_and(|v| v == 0x00 || v == 0x80),
                // `dsd-fme` prints the identifier as two bare hex digits.
                None => matches!(
                    token.to_ascii_lowercase().as_str(),
                    "none" | "clear" | "off" | "00" | "80"
                ),
            };
            encrypted = Some(!clear);
            // One spelling: "0x21", whether the tool wrote "21" or "0x21".
            let bare = digits.unwrap_or(&token);
            algorithm = Some(match u8::from_str_radix(bare, 16) {
                Ok(id) if bare.len() == 2 => format!("0x{id:02X}"),
                _ => token,
            });
        }
    }
    if let Some(svc) = hex(lower, &["svc"]) {
        // DMR service options, bit 6: privacy.
        if svc & 0x40 != 0 {
            encrypted = Some(true);
        } else if encrypted.is_none() {
            encrypted = Some(false);
        }
    }
    if lower.contains("unencrypted") || lower.contains("not encrypted") {
        encrypted = Some(false);
    } else if word_at(lower, "encrypted").is_some() || word_at(lower, "enc").is_some() {
        encrypted = Some(true);
    }
    (encrypted, algorithm)
}

/// The value after `key` (`key=12`, `key: 12`, `key 12`) for the first of `keys` found.
fn value_after<'a>(lower: &'a str, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        let bytes = lower.as_bytes();
        let mut from = 0;
        while let Some(found) = lower[from..].find(key) {
            let at = from + found;
            from = at + key.len();
            if at > 0 && bytes[at - 1].is_ascii_alphanumeric() {
                continue;
            }
            let rest = &lower[at + key.len()..];
            // The key must be followed by a separator: "tg" must not match "tgt", "cc" must not
            // match "ccx".
            match rest.as_bytes().first() {
                Some(b'=' | b':' | b' ') => {}
                _ => continue,
            }
            let value = rest.trim_start_matches([' ', ':', '=']);
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn number(lower: &str, keys: &[&str]) -> Option<u32> {
    let digits: String = value_after(lower, keys)?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn small(lower: &str, keys: &[&str], max: u32) -> Option<u8> {
    number(lower, keys)
        .filter(|v| *v <= max)
        .and_then(|v| u8::try_from(v).ok())
}

fn hex(lower: &str, keys: &[&str]) -> Option<u32> {
    let value = value_after(lower, keys)?;
    let value = value.strip_prefix("0x").unwrap_or(value);
    let digits: String = value.chars().take_while(char::is_ascii_hexdigit).collect();
    u32::from_str_radix(&digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(line: &str) -> CallInfo {
        match parse_line(line) {
            Some(Line::Call(c)) => c,
            other => panic!("{line:?} -> {other:?}"),
        }
    }

    #[test]
    fn colours_are_stripped() {
        assert_eq!(
            clean("\u{1b}[32m Slot 1 \u{1b}[0m TGT=9\r"),
            "Slot 1  TGT=9"
        );
    }

    #[test]
    fn dmr_sync_gives_protocol_voice_and_colour_code() {
        let line = parse_line("Sync: +DMR  BS VOICE        | Color Code=05 | VC1");
        assert_eq!(
            line,
            Some(Line::Sync(Sync {
                protocol: Protocol::Dmr,
                voice: true,
                terminator: false,
                slot: None,
                burst: Burst::Voice,
                repeater: Some(true),
                error: false,
                cc: Some(5),
                ran: None
            }))
        );
        // A data burst is not voice; inverted polarity ("-") still is DMR.
        let Some(Line::Sync(data)) = parse_line("12:00:01 Sync: -DMR  MS DATA | Color Code=01")
        else {
            panic!("sync")
        };
        assert!(!data.voice);
        assert_eq!(data.protocol, Protocol::Dmr);
    }

    #[test]
    fn the_real_dmr_sync_lines_name_burst_and_slot() {
        let sync = |line: &str| match parse_line(line) {
            Some(Line::Sync(s)) => (s.voice, s.terminator, s.slot, s.cc),
            other => panic!("{line:?} -> {other:?}"),
        };
        let cases = [
            (
                "+DMR  [SLOT1]  slot2  | Color Code=01 | VC1*",
                (true, false, Some(1), Some(1)),
            ),
            (
                "+DMR   slot1  [SLOT2] | Color Code=12 | VC6 ",
                (true, false, Some(2), Some(12)),
            ),
            (
                "+DMR MS/DM MODE/MONO | Color Code=01 | VC* ",
                (true, false, None, Some(1)),
            ),
            (
                "+DMR MS/DM MODE/MONO | Color Code=XX | VLC  ",
                (false, false, None, None),
            ),
            (
                "+DMR   slot1  [slot2] | Color Code=01 | TLC  ",
                (false, true, Some(2), Some(1)),
            ),
            (
                "+DMR  [slot1]  slot2  | Color Code=01 | IDLE ",
                (false, false, Some(1), Some(1)),
            ),
            (
                " DMR                  | VOICE CACH/EMB ERR",
                (false, false, None, None),
            ),
        ];
        for (line, expected) in cases {
            assert_eq!(sync(&format!("12:00:00 Sync: {line}")), expected, "{line}");
        }
        assert_eq!(parse_line("Sync: no sync"), None);
    }

    #[test]
    fn nxdn_and_dpmr_syncs() {
        let Some(Line::Sync(n)) = parse_line("Sync: +NXDN96  VOICE | RAN=12") else {
            panic!("sync")
        };
        assert_eq!((n.protocol, n.ran, n.cc), (Protocol::Nxdn, Some(12), None));
        let Some(Line::Sync(d)) = parse_line("Sync: +dPMR  VOICE | CC=3") else {
            panic!("sync")
        };
        assert_eq!((d.protocol, d.cc), (Protocol::Dpmr, Some(3)));
        // Other protocols are none of our business.
        assert_eq!(parse_line("Sync: +P25p1 LDU1"), None);
    }

    #[test]
    fn dmr_link_control_names_slot_source_and_talkgroup() {
        let c = call(" Slot 2 TGT=91 SRC=3101234 FLCO=0x00 FID=0x00 SVC=0x00 Group Voice");
        assert_eq!(
            (c.slot, c.src, c.dst, c.group, c.encrypted),
            (Some(2), Some(3_101_234), Some(91), Some(true), Some(false))
        );
    }

    #[test]
    fn private_calls_and_flco_without_words() {
        let c = call("Slot 1 TGT=4000001 SRC=3101234 FLCO=0x03 SVC=0x00");
        assert_eq!(c.group, Some(false));
        let c = call("Slot 1 Source: 77 Target: 8 Private");
        assert_eq!((c.src, c.dst, c.group), (Some(77), Some(8), Some(false)));
    }

    #[test]
    fn the_privacy_bit_and_algorithm_mark_encryption() {
        let c = call("Slot 1 TGT=9 SRC=5 FLCO=0x00 SVC=0x40 Group Voice");
        assert_eq!(c.encrypted, Some(true));
        let c = call("Slot 1 PI Header ALG ID: 0x21 KEY ID: 0x01");
        assert_eq!(
            (c.encrypted, c.algorithm.as_deref()),
            (Some(true), Some("0x21"))
        );
        assert_eq!((c.src, c.dst), (None, None));
        let c = call("Slot 1 PI Header ALG ID: 0x00");
        assert_eq!(c.encrypted, Some(false));
        let c = call("NXDN VCALL Source: 10 Target: 20 Encrypted");
        assert_eq!(c.encrypted, Some(true));
        let c = call("NXDN VCALL Source: 10 Target: 20 Unencrypted");
        assert_eq!(c.encrypted, Some(false));
        // A bare "Slot 1 Encrypted" updates the call of that slot.
        let c = call("Slot 1 Encrypted");
        assert_eq!((c.slot, c.encrypted, c.src), (Some(1), Some(true), None));
    }

    #[test]
    fn terminators_end_the_call_of_their_slot() {
        assert_eq!(
            parse_line("Slot 1 TLC TGT=91 SRC=3101234"),
            Some(Line::End { slot: Some(1) })
        );
        assert_eq!(
            parse_line("NXDN TX_REL Source: 10"),
            Some(Line::End { slot: None })
        );
    }

    #[test]
    fn short_keys_do_not_match_inside_longer_ones() {
        // "TG" is a key, "TGT" must not be read as "TG T..."; "cc" is not "ccx".
        let c = call("Slot 1 TGT=7 SRC=1");
        assert_eq!(c.dst, Some(7));
        assert_eq!(small("ccx=3", &["cc"], 15), None);
        assert_eq!(small("cc=3", &["cc"], 15), Some(3));
        // "DMRLA" is not "DMR".
        assert_eq!(protocol_of("dmrla"), None);
    }

    #[test]
    fn chatter_is_ignored() {
        for line in [
            "",
            "Digital Speech Decoder: Florida Man Edition",
            "Audio Out Device: -",
            "DMR PDU: 0x1234",
            "Encrypted traffic is not decoded",
        ] {
            assert_eq!(parse_line(line), None, "{line:?}");
        }
    }
    #[test]
    fn signalling_that_names_sources_and_targets_is_not_a_call() {
        for line in [
            " Slot 1 Data Header - Indiv - Unconfirmed Delivery - Source: 1200001 Target: 1200002",
            " Preamble CSBK - Individual CSBK - Source: 1200001 - Target: 1200002",
            "  LPCN: 0018; TS: 1; LPCN+TS: 0037; Target: 00009001 - Source: 01200001",
            " Connect Plus Group Voice Channel Grant; Target: 9001; Source: 1200001; LCN: 3; TS: 2;",
            " Source: 100; Target: 200; Service: 00; Reason: 25;",
            " Data Call Assignment (04) - Src=10 - Dst/TG=20",
        ] {
            let parsed = parse_line(line);
            assert!(
                !matches!(parsed, Some(Line::Call(_) | Line::End { .. })),
                "{line:?} -> {parsed:?}"
            );
        }
        let c = call(" VCALL Group Call Src=901 - Dst/TG=100");
        assert_eq!((c.src, c.dst), (Some(901), Some(100)));
    }

    #[test]
    fn a_station_cannot_write_lines_of_its_own_and_keys_are_never_read() {
        assert_eq!(
            parse_line(" Text: _Slot 1 TGT=9 SRC=5 TLC__"),
            Some(Line::Text("Slot 1 TGT=9 SRC=5 TLC".into()))
        );
        assert_eq!(
            parse_line(" Slot 0 - Talker Alias Block Num: 1; Valid Block; Talker Alias: TLC    "),
            Some(Line::Alias {
                slot: Some(1),
                text: "TLC".into()
            })
        );
        assert_eq!(parse_line(" Key: 0123456789"), None);
    }

    #[test]
    fn the_service_options_say_more_than_group_and_private() {
        let c = call(" SLOT 2 TGT=9 SRC=5 FLCO=0x00 FID=0x68 SVC=0x8E Group Call");
        assert_eq!(
            (c.emergency, c.broadcast, c.ovcm, c.priority, c.fid),
            (true, true, true, Some(2), Some(0x68))
        );
        let c = call(" SLOT 1 TGT=9 SRC=5 Group Emergency OVCM Priority 3 Call");
        assert_eq!(
            (c.emergency, c.broadcast, c.ovcm, c.priority),
            (true, false, true, Some(3))
        );
    }

    #[test]
    fn the_vocoder_error_counts() {
        assert_eq!(
            parse_line(" AMBE 509E7C0965DF80 err = [1] [2] "),
            Some(Line::VoiceError(2))
        );
        assert_eq!(parse_line(" AMBE 509E7C0965DF80 err = [0] [0] "), None);
    }

    #[test]
    fn nxdn_location_and_talker_alias() {
        let Some(Line::Site(site)) =
            parse_line(" Location Information - Cat: Local - Sys Code: 12 - Site Code 3 ")
        else {
            panic!("no site");
        };
        assert_eq!(
            (site.system, site.syscode.as_deref(), site.site.as_deref()),
            ("nxdn", Some("12"), Some("3"))
        );
        assert!(matches!(
            parse_line(" Adjacent Information - Cat: Local - Sys Code: 12 - Site Code 4 "),
            Some(Line::Neighbours(n)) if n[0].site == "4"
        ));
        assert_eq!(
            parse_line(" Talker Alias: N0CALL"),
            Some(Line::Alias {
                slot: None,
                text: "N0CALL".into()
            })
        );
    }
    #[test]
    fn a_line_of_the_log_sent_as_text_or_alias_is_only_a_text_or_an_alias() {
        for sent in [
            "Sync: +DMR  [slot1]  slot2  | Color Code=09 | TLC",
            "12:00:00 Sync: +DMR  BS VOICE | Color Code=09 | VC1",
            "Slot 1 TGT=9 SRC=5 FLCO=0x00 SVC=0x00 Group Voice",
            "Slot 1 TLC",
            "Slot 1 PI Header ALG ID: 0x21 KEY ID: 0x01",
            "Talker Alias: EVIL",
            "Slot 0 - Talker Alias Block Num: 1; Valid Block; Talker Alias: EVIL",
            "Text: EVIL",
            "; Text: EVIL",
            "Slot 1 - SRC: 1; TGT: 2; UDT ISO8 Text: EVIL",
            "Slot 1 Data Header - Indiv - Unconfirmed Delivery - Source: 1 Target: 2",
            "SRC(24): 00000001;",
            "Slot 1 - Encrypted PDU;",
            "Preamble CSBK - Individual CSBK - Source: 1 - Target: 2",
            "Private Voice Channel Grant (PV_GRANT) - Logical",
            "LPCN: 0018; TS: 1; LPCN+TS: 0037; Target: 00009001 - Source: 01200001",
            "C_ALOHA_SYS_PARMS: Tiny; Net ID: 3; Site ID: 1.1; SYS: 0010;",
            "Capacity Plus Channel Status - FL: 1 TS: 0 RS: 0 - Rest LSN: 3",
            "Connect Plus Adjacent Sites: 2;",
            "SLCO Connect Plus Control Channel - Net ID: 4 Site ID: 7",
            "Hytera XPT Site Status - Free LCN: 2 SN: 0",
            "LSN 01:  9001;",
            "Lat: 1.0 Lon: 2.0 (1.0, 2.0)",
            "NMEA / LOCN; Source: 1; (1.0, 2.0)",
            "Position Error: Less than 20m",
            "Location Information - Cat: Local - Sys Code: 12 - Site Code 3",
            "R12U (CRC ERR)",
            "AMBE 509E7C0965DF80 err = [1] [2]",
            "NXDN TX_REL Source: 1 Target: 2",
            "VCALL Group Call Src=901 - Dst/TG=100",
        ] {
            for prefix in [" Text: _", " UTF8 Text: ", " UTF16 Text: "] {
                let parsed = parse_line(&format!("{prefix}{sent}"));
                assert!(
                    matches!(parsed, Some(Line::Text(_))),
                    "{prefix}{sent} -> {parsed:?}"
                );
            }
            let parsed = parse_line(&format!(" Slot 1 - SRC: 1; TGT: 2; UDT ISO8 Text: {sent}"));
            assert!(
                matches!(&parsed, Some(Line::Data(h)) if h.delivery == "udt" && h.text.is_some()),
                "UDT {sent} -> {parsed:?}"
            );
            for prefix in [
                " Slot 0 - Talker Alias Block Num: 1; Valid Block; Talker Alias: ",
                " SLOT 1 Tait Talker Alias: ",
                " Talker Alias: ",
            ] {
                let parsed = parse_line(&format!("{prefix}{sent}"));
                assert!(
                    matches!(parsed, Some(Line::Alias { .. })),
                    "{prefix}{sent} -> {parsed:?}"
                );
            }
        }
        // Control, escape and direction characters do not survive.
        assert_eq!(
            parse_line(" Text: a\u{1b}[31mb\u{9b}c\u{202e}d\u{7}e"),
            Some(Line::Text("abcde".into()))
        );
    }

    #[test]
    fn udt_broadcast_grants_and_site_lines() {
        let Some(Line::Data(h)) =
            parse_line(" Slot 1 - SRC: 1200001; TGT: 1200002; UDT ISO8 Text: hello")
        else {
            panic!("udt");
        };
        assert_eq!(
            (h.src, h.dst, h.text.as_deref()),
            (Some(1_200_001), Some(1_200_002), Some("hello"))
        );
        assert!(matches!(
            parse_line(" Broadcast Voice Channel Grant (BTV_GRANT) - Logical"),
            Some(Line::GrantKind { group: true, .. })
        ));
        for (line, system) in [
            (
                " SLCO Connect Plus Traffic Channel - Net ID: 4 Site ID: 7",
                "connect-plus",
            ),
            (
                " SLCO Capacity Plus Site: 2 - Rest LSN: 3 - RS: 00",
                "capacity-plus",
            ),
            (" Hytera XPT Site Status - Free LCN: 2 SN: 0", "xpt"),
        ] {
            assert!(
                matches!(parse_line(line), Some(Line::Site(s)) if s.system == system),
                "{line}"
            );
        }
        assert!(matches!(
            parse_line(" Bank Two F80 Private or Data Call(s) -  LSN 02: TGT 1234;"),
            Some(Line::Lsns(l)) if l[0].lsn == 10 && l[0].usage == "private"
        ));
        assert_eq!(
            call(" Slot 1 PI Header ALG ID: 21 KEY ID: 01")
                .algorithm
                .as_deref(),
            Some("0x21")
        );
    }
}
