//! The datagrams `tetra-rx` of osmo-tetra-sq5bpf sends when `TETRA_HACK_PORT` is set (the
//! interface of the "telive" receiver), and the few lines of its console output the adapter reads.
//!
//! Layouts are taken from the sources (`src/tetra_upper_mac.c`, `src/lower_mac/tetra_lower_mac.c`,
//! `src/tetra_sds.c` at the commit pinned in the Dockerfile); `NETINFO1` and `ENCINFO1` were also
//! captured from a real `tetra-rx` run (`tests/tetra/transcripts/generator-sync.udp`).
//!
//! The console carries more than the datagrams (neighbour details, channel allocations, the use
//! of the timeslots, set-up details, mobility management PDU names): [`Console`] reads it.
//!
//! Text datagrams: `TETMON_begin FUNC:<name> KEY:VALUE ... RX:0 TETMON_end`, NUL-terminated, in
//! some cases padded with unspecified bytes after the NUL. Voice datagram: `TRA:<usage marker,
//! hex> RX:<id>\0` (13 bytes) followed by 690 native-endian `int16` values, the ETSI channel
//! decoder's input block of one traffic slot.

use serde_json::{Map, Value, json};

/// Size of the voice block after the 13-byte header: 690 `int16`.
pub const VOICE_BLOCK_BYTES: usize = 690 * 2;
const VOICE_HEADER: usize = 13;

/// A parsed datagram.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// A burst was received (sent for every one).
    Burst,
    /// Cell identity from the synchronisation burst, with the frequencies and local area of the
    /// last system information.
    NetInfo {
        colour_code: u8,
        mcc: u16,
        mnc: u16,
        dl_hz: u32,
        ul_hz: u32,
        la: u16,
        /// 0 unknown, 1 air interface encryption off, 2 on (from the system information).
        crypt: u8,
    },
    /// Cell level encryption state and which MAC encryption modes were seen (bit n = mode n).
    EncInfo { crypt: u8, seen: u8 },
    /// Neighbour cell (D-NWRK-BROADCAST) or the carrier of the serving cell.
    FreqInfoCell {
        dl_hz: u32,
        ul_hz: Option<u32>,
        mcc: Option<u16>,
        mnc: Option<u16>,
        la: Option<u16>,
    },
    /// Downlink carrier a traffic channel was allocated on.
    FreqInfoChannel { dl_hz: u32 },
    Setup {
        usage: u32,
        called: u32,
        calling: u32,
        cid: u32,
        /// Notification indicator, when one was sent.
        notification: Option<u8>,
    },
    Connect {
        called: u32,
        usage: u32,
        cid: u32,
        /// Whether the addressed party owns the call.
        call_owner: Option<bool>,
        notification: Option<u8>,
    },
    TxGranted {
        called: u32,
        usage: u32,
        cid: u32,
        /// The transmitting party, when the PDU names it.
        talker: Option<u32>,
        /// Transmission grant: 0 granted, 1 not granted, 2 queued, 3 granted to another.
        grant: Option<u8>,
        /// Whether others may ask to transmit.
        request_allowed: Option<bool>,
        /// The encryption control bit, as sent.
        encryption_control: Option<u8>,
        notification: Option<u8>,
    },
    Release {
        called: u32,
        cid: u32,
        reason: Option<String>,
    },
    Status {
        called: u32,
        calling: u32,
        status: u32,
    },
    /// Decoded short data (`SDSDEC`): the decoder's own description.
    Sds {
        called: Option<u32>,
        calling: Option<u32>,
        text: Option<String>,
        protocol: Option<String>,
        info: String,
        /// Position of a location report, as the decoder computed it.
        position: Option<Position>,
    },
    /// Any other CMCE PDU the decoder recognised: the name and the address it came with.
    Pdu {
        name: String,
        ssi: u32,
        usage: u32,
        /// Address type of the MAC header (1 SSI, 3 USSI, 4 SMI, 5 SSI and event label, 6 SSI
        /// and usage marker).
        address_type: u8,
        /// Encryption mode of the MAC header; 0 is clear.
        mode: u8,
    },
    /// One traffic slot of voice.
    Voice { usage: u32, block: Vec<u8> },
}

/// Parse one datagram; `None` for anything that is not understood.
#[must_use]
pub fn parse_datagram(data: &[u8]) -> Option<Message> {
    if data.starts_with(b"TRA:") {
        let usage = std::str::from_utf8(data.get(4..6)?)
            .ok()
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())?;
        let block = data.get(VOICE_HEADER..VOICE_HEADER + VOICE_BLOCK_BYTES)?;
        return Some(Message::Voice {
            usage,
            block: block.to_vec(),
        });
    }
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let text = String::from_utf8_lossy(&data[..end]);
    parse_text(&text)
}

fn parse_text(text: &str) -> Option<Message> {
    let mut text = text.trim();
    // A neighbour with an extended carrier is built by appending a second header to the first
    // without a separator; the second one is complete.
    if text.starts_with("TETMON_begin FUNC:FREQINFO1 ")
        && let Some(at) = text.rfind("TETMON_begin ")
    {
        text = &text[at..];
    }
    let body = text.strip_prefix("TETMON_begin ")?;
    let body = body.strip_suffix("TETMON_end").unwrap_or(body).trim();
    let function_text = body.strip_prefix("FUNC:")?;
    // The short data description is free text with brackets and colons of its own.
    for prefix in ["SDSDEC [", "SDS ["] {
        if let Some(rest) = function_text.strip_prefix(prefix) {
            if prefix == "SDS [" {
                // The raw bit dump of the PDU; SDSDEC follows with the decoded form.
                return None;
            }
            let inner = rest
                .rfind("] RX:")
                .map_or_else(|| rest.trim_end_matches(']'), |at| &rest[..at]);
            return Some(parse_sds(inner));
        }
    }
    let fields = Fields::new(function_text);
    let int = |key: &str| fields.get(key).and_then(|v| v.parse::<u32>().ok());
    let hex = |key: &str| {
        fields
            .get(key)
            .and_then(|v| u32::from_str_radix(v, 16).ok())
    };
    let small = |value: Option<u32>| value.and_then(|v| u16::try_from(v).ok());
    let byte = |key: &str| int(key).and_then(|v| u8::try_from(v).ok());
    let flag = |key: &str| byte(key).map(|v| v != 0);
    // Zero is what the decoder prints when the PDU had no notification indicator.
    let notification = || byte("NID").filter(|v| *v != 0);
    match fields.function.as_str() {
        "BURST" => Some(Message::Burst),
        "NETINFO1" => Some(Message::NetInfo {
            colour_code: u8::try_from(hex("CCODE")?).ok()?,
            mcc: small(hex("MCC"))?,
            mnc: small(hex("MNC"))?,
            dl_hz: int("DLF").unwrap_or(0),
            ul_hz: int("ULF").unwrap_or(0),
            la: small(int("LA")).unwrap_or(0),
            crypt: u8::try_from(int("CRYPT").unwrap_or(0)).ok()?,
        }),
        "ENCINFO1" => Some(Message::EncInfo {
            crypt: u8::try_from(int("CRYPT").unwrap_or(0)).ok()?,
            seen: u8::try_from(hex("ENC").unwrap_or(0)).ok()?,
        }),
        // Neighbour cells carry the identity in hexadecimal like NETINFO1 (`%4.4x`), the
        // local area in decimal.
        "FREQINFO1" => Some(Message::FreqInfoCell {
            dl_hz: int("DLF")?,
            ul_hz: int("ULF"),
            mcc: small(hex("MCC")),
            mnc: small(hex("MNC")),
            la: small(int("LA")),
        }),
        "FREQINFO2" => Some(Message::FreqInfoChannel { dl_hz: int("DLF")? }),
        "DSETUPDEC" => Some(Message::Setup {
            usage: int("IDX").unwrap_or(0),
            called: int("SSI")?,
            calling: int("SSI2").unwrap_or(0),
            cid: int("CID")?,
            notification: notification(),
        }),
        "DCONNECTDEC" => Some(Message::Connect {
            called: int("SSI")?,
            usage: int("IDX").unwrap_or(0),
            cid: int("CID")?,
            call_owner: flag("CALLOWN"),
            notification: notification(),
        }),
        "DTXGRANTDEC" => Some(Message::TxGranted {
            called: int("SSI")?,
            usage: int("IDX").unwrap_or(0),
            cid: int("CID")?,
            talker: int("SSI2"),
            grant: byte("TXGRANT"),
            // The bit says whether transmission requests are barred.
            request_allowed: flag("TXPERM").map(|barred| !barred),
            encryption_control: byte("ENCC"),
            notification: notification(),
        }),
        "DRELEASEDEC" => Some(Message::Release {
            called: int("SSI")?,
            cid: int("CID")?,
            reason: fields.bracket.clone(),
        }),
        "DSTATUSDEC" => Some(Message::Status {
            called: int("SSI")?,
            calling: int("SSI2").unwrap_or(0),
            status: int("STATUS")?,
        }),
        "AFCVAL" => None,
        name => {
            // The generic line: `FUNC:<PDU name> SSI:%8.8i IDX:%3.3i IDT:%i ENCR:%i`.
            let ssi = int("SSI")?;
            Some(Message::Pdu {
                name: name.to_owned(),
                ssi,
                usage: int("IDX").unwrap_or(0),
                address_type: byte("IDT").unwrap_or(0),
                mode: byte("ENCR").unwrap_or(0),
            })
        }
    }
}

/// `KEY:VALUE` pairs after the function name. The name itself may contain spaces
/// (`D-TX CEASED`), and a pair may be followed by a bracketed free text (`NID:5 [reason]`).
struct Fields {
    function: String,
    pairs: Vec<(String, String)>,
    bracket: Option<String>,
}

impl Fields {
    fn new(text: &str) -> Self {
        let (head, bracket) = match (text.find('['), text.rfind(']')) {
            (Some(open), Some(close)) if open < close => (
                format!("{}{}", &text[..open], &text[close + 1..]),
                Some(text[open + 1..close].trim().to_owned()),
            ),
            _ => (text.to_owned(), None),
        };
        let mut function = Vec::new();
        let mut pairs = Vec::new();
        for token in head.split_whitespace() {
            match token.split_once(':') {
                Some((key, value))
                    if !key.is_empty()
                        && key
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) =>
                {
                    pairs.push((key.to_owned(), value.to_owned()));
                }
                _ if pairs.is_empty() => function.push(token),
                _ => {}
            }
        }
        // The first token is `FUNC:` stripped already, so the first pair-less words are the name.
        Self {
            function: function.join(" "),
            pairs,
            bracket,
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// `CPTI:1 CalledSSI:... CallingSSI:... CallingEXT:... UserData4: len:.. protoid:82(TEXT ..)
/// SDS-TL:[...] DATA:[text]` (see `sds.c`); everything is optional.
fn parse_sds(description: &str) -> Message {
    let number = |label: &str| {
        description.find(label).and_then(|at| {
            let rest = &description[at + label.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u32>().ok()
        })
    };
    let protocol = description.find("protoid:").map(|at| {
        let rest = &description[at + "protoid:".len()..];
        // `82(Text messaging)`: the number and the name, as printed.
        match rest.find(')') {
            Some(close) => rest[..=close].to_owned(),
            None => rest.split_whitespace().next().unwrap_or("").to_owned(),
        }
    });
    let text = description.find("DATA:[").map(|at| {
        let rest = &description[at + "DATA:[".len()..];
        rest.rfind(']')
            .map_or(rest, |close| &rest[..close])
            .trim()
            .to_owned()
    });
    let info: String = description
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    Message::Sds {
        called: number("CalledSSI:"),
        calling: number("CallingSSI:").filter(|v| *v != 0),
        text: text.filter(|t| !t.is_empty()),
        protocol,
        info: info.trim().to_owned(),
        position: parse_position(description),
    }
}

/// `... lat:52.500000N lon:13.400000E ... speed: 0.0km/h ...` in a location report.
fn parse_position(description: &str) -> Option<Position> {
    // Only the location protocol's own text: a text message may say anything.
    let report = &description[description.find("LIP:[")?..];
    let value = |label: &str| {
        let rest = report[report.find(label)? + label.len()..].trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let number: f64 = rest[..end].parse().ok()?;
        Some((number, rest[end..].chars().next()))
    };
    let signed = |label: &str, negative: char, limit: f64| {
        let (number, hemisphere) = value(label)?;
        let number = if hemisphere? == negative {
            -number
        } else {
            number
        };
        (number.abs() <= limit).then_some(number)
    };
    Some(Position {
        lat: signed("lat:", 'S', 90.0)?,
        lon: signed("lon:", 'W', 180.0)?,
        speed_kmh: value("speed:").map(|(v, _)| v),
    })
}

/// Coordinates from a location report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
    pub speed_kmh: Option<f64>,
}

/// What the adapter reads from `tetra-rx`'s console: the system information line, which holds the
/// service details the datagrams leave out.
///
/// `BNCH SYSINFO (DL 392000000 Hz, UL 382000000 Hz), service_details 0x00e2 LA:1`
#[must_use]
pub fn parse_sysinfo_line(line: &str) -> Option<SysInfo> {
    let rest = &line[line.find("BNCH SYSINFO (DL ")? + "BNCH SYSINFO (DL ".len()..];
    let (dl, rest) = rest.split_once(" Hz, UL ")?;
    let (ul, rest) = rest.split_once(" Hz), service_details 0x")?;
    let (details, rest) = rest.split_once(" LA:")?;
    let la: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some(SysInfo {
        dl_hz: dl.trim().parse().ok()?,
        ul_hz: ul.trim().parse().ok()?,
        service_details: u16::from_str_radix(details.trim(), 16).ok()?,
        la: la.parse().ok()?,
    })
}

/// A system information broadcast as `tetra-rx` prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysInfo {
    pub dl_hz: u32,
    pub ul_hz: u32,
    pub service_details: u16,
    pub la: u16,
}

/// A neighbour cell as far as it is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NeighbourInfo {
    pub dl_hz: u32,
    pub ul_hz: Option<u32>,
    pub mcc: Option<u16>,
    pub mnc: Option<u16>,
    pub la: Option<u16>,
    /// The serving cell's number for this neighbour.
    pub cell_id: Option<u8>,
    /// Cell load: 0 unknown, 1 low, 2 medium, 3 high.
    pub load: Option<u8>,
    /// Whether it is synchronised with the serving cell.
    pub synced: Option<bool>,
}

impl NeighbourInfo {
    #[must_use]
    pub fn describe(&self) -> Map<String, Value> {
        let mut data = Map::new();
        data.insert("dl_hz".into(), json!(self.dl_hz));
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                data.insert(key.into(), value);
            }
        };
        put("ul_hz", self.ul_hz.map(Value::from));
        put("mcc", self.mcc.map(Value::from));
        put("mnc", self.mnc.map(Value::from));
        put("la", self.la.map(Value::from));
        put("cell_id", self.cell_id.map(Value::from));
        put("load", self.load.filter(|v| *v != 0).map(Value::from));
        put("synced", self.synced.map(Value::from));
        data
    }
}

/// A channel the cell assigned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allocation {
    pub dl_hz: u32,
    /// Whom it was assigned to, with the usage marker when the header carried one.
    pub ssi: Option<u32>,
    pub usage: Option<u8>,
    /// Timeslots 1..=4; empty when not said.
    pub slots: Vec<u8>,
    /// "downlink", "uplink" or "both".
    pub direction: Option<&'static str>,
}

impl Allocation {
    #[must_use]
    pub fn describe(&self) -> Map<String, Value> {
        let mut data = Map::new();
        data.insert("dl_hz".into(), json!(self.dl_hz));
        if let Some(ssi) = self.ssi {
            data.insert("ssi".into(), json!(ssi));
        }
        if let Some(usage) = self.usage {
            data.insert("usage".into(), json!(usage));
        }
        if !self.slots.is_empty() {
            data.insert("slots".into(), json!(self.slots));
        }
        if let Some(direction) = self.direction {
            data.insert("direction".into(), json!(direction));
        }
        data
    }
}

/// What the access assignment says a downlink timeslot is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotUse {
    Unallocated,
    AssignedControl,
    CommonControl,
    Reserved,
    Traffic,
}

impl SlotUse {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Unallocated => "unallocated",
            Self::AssignedControl => "assigned-control",
            Self::CommonControl => "common-control",
            Self::Reserved => "reserved",
            Self::Traffic => "traffic",
        }
    }
}

/// What a set-up says about the kind of call, which its datagram leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupInfo {
    pub cid: u32,
    /// The basic service information octet.
    pub basic: u8,
    /// Call priority; 0 is "not defined".
    pub priority: u8,
    pub duplex: bool,
}

impl SetupInfo {
    #[must_use]
    pub fn end_to_end(&self) -> bool {
        self.basic & 0x10 != 0
    }

    /// The communication type of the basic service information.
    #[must_use]
    pub fn call_type(&self) -> &'static str {
        match (self.basic >> 2) & 3 {
            0 => "individual",
            1 => "group",
            2 => "acknowledged-group",
            _ => "broadcast",
        }
    }
}

/// Something read from the decoder's console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsoleLine {
    SysInfo(SysInfo),
    /// The common cipher key identifier the cell broadcasts.
    CckId(u16),
    /// Load of the serving cell and the neighbours of a network broadcast.
    Network {
        load: Option<u8>,
        neighbours: Vec<NeighbourInfo>,
    },
    Allocation(Allocation),
    Slot {
        slot: u8,
        usage: SlotUse,
    },
    Setup(SetupInfo),
    /// A mobility management PDU (registration and the like) and whom it was sent to.
    Mobility {
        ssi: u32,
        name: String,
    },
}

/// Reads the console line by line; two facts are spread over two lines.
#[derive(Debug, Default)]
pub struct Console {
    /// Timeslot of the access assignment whose content follows.
    slot: Option<u8>,
    /// Call identifier, priority line of a set-up being printed.
    setup: Option<(u32, bool)>,
}

impl Console {
    /// Everything understood in one line.
    pub fn line(&mut self, line: &str) -> Vec<ConsoleLine> {
        let mut out = Vec::new();
        if let Some(at) = line.find("TMV-UNITDATA.ind ") {
            self.slot = None;
            let rest = &line[at + "TMV-UNITDATA.ind ".len()..];
            if rest.trim_end().ends_with("ACCESS-ASSIGN") {
                // `mn/fn/tn/sn`. The decoder counts timeslots 0..3 after a synchronisation
                // burst and wraps at 4 afterwards, so the slot is `tn` modulo 4, plus one.
                self.slot = rest
                    .split_whitespace()
                    .next()
                    .and_then(|time| time.split('/').nth(2))
                    .and_then(|tn| tn.parse::<u8>().ok())
                    .map(|tn| tn % 4 + 1);
            }
        } else if line.starts_with("ACCESS-ASSIGN PDU:") {
            let usage = line.find("DL_USAGE: ").and_then(|at| {
                let rest = &line[at + "DL_USAGE: ".len()..];
                [
                    ("Unallocated", SlotUse::Unallocated),
                    ("Assigned control", SlotUse::AssignedControl),
                    ("Common control", SlotUse::CommonControl),
                    ("Reserved", SlotUse::Reserved),
                    ("Traffic", SlotUse::Traffic),
                ]
                .into_iter()
                .find(|(name, _)| rest.starts_with(name))
                .map(|(_, usage)| usage)
            });
            if let (Some(slot), Some(usage)) = (self.slot.take(), usage) {
                out.push(ConsoleLine::Slot { slot, usage });
            }
        } else if let Some(info) = parse_sysinfo_line(line) {
            out.push(ConsoleLine::SysInfo(info));
            if let Some(cck) = number_after(line, "CCK ID ").and_then(|v| u16::try_from(v).ok()) {
                out.push(ConsoleLine::CckId(cck));
            }
        } else if let Some(at) = line.find("D_NWRK_BROADCAST:[") {
            out.push(parse_network(&line[at..]));
        } else if let Some(at) = line.find("RESOURCE Encr=") {
            parse_resource(&line[at..], &mut out);
        } else if line.starts_with("Call identifier:") && line.contains("Duplex:") {
            self.setup = number_after(line, "Call identifier:")
                .zip(number_after(line, "Duplex:"))
                .map(|(cid, duplex)| (cid, duplex != 0));
        } else if line.starts_with("Basicinfo:0x") {
            let basic = line
                .get("Basicinfo:0x".len().."Basicinfo:0x".len() + 2)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            let priority = number_after(line, "Callprio:").and_then(|v| u8::try_from(v).ok());
            if let (Some((cid, duplex)), Some(basic), Some(priority)) =
                (self.setup.take(), basic, priority)
            {
                out.push(ConsoleLine::Setup(SetupInfo {
                    cid,
                    basic,
                    priority,
                    duplex,
                }));
            }
        }
        out
    }
}

/// The unsigned number that directly follows `label`.
fn number_after(text: &str, label: &str) -> Option<u32> {
    let rest = &text[text.find(label)? + label.len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// `D_NWRK_BROADCAST:[ cell_reselect:0x1234 cell_load:1 ... NCI:[cell_id:1 cell_resel:0
/// neigh_synced:1 cell_load:2 carrier:1001 425025000Hz ... MCC:262 MNC:42 LA:2] ...`
fn parse_network(line: &str) -> ConsoleLine {
    let mut parts = line.split("NCI:[");
    let load = parts
        .next()
        .and_then(|head| number_after(head, "cell_load:"))
        .and_then(|v| u8::try_from(v).ok())
        .filter(|v| *v <= 3);
    let neighbours = parts
        .filter_map(|part| {
            let part = part.split(']').next().unwrap_or(part);
            let small = |label: &str| number_after(part, label).and_then(|v| u16::try_from(v).ok());
            let byte = |label: &str| number_after(part, label).and_then(|v| u8::try_from(v).ok());
            // An extended carrier overrides the one derived from the serving cell's band.
            let main = part.find("carrier:").and_then(|at| {
                let hz = part[at..].split_whitespace().nth(1)?;
                hz.strip_suffix("Hz")?.parse().ok()
            });
            Some(NeighbourInfo {
                dl_hz: number_after(part, " freq:").or(main).filter(|v| *v != 0)?,
                ul_hz: number_after(part, "uplink:").filter(|v| *v != 0),
                mcc: small("MCC:"),
                mnc: small("MNC:"),
                la: small("LA:"),
                cell_id: byte("cell_id:"),
                load: byte("cell_load:").filter(|v| *v <= 3),
                synced: byte("neigh_synced:").map(|v| v != 0),
            })
        })
        .collect();
    ConsoleLine::Network { load, neighbours }
}

/// `RESOURCE Encr=0, Length=12 Addr=SSI + Usage Marker(9001/U5) ChanAlloc=Replace
/// (TN4/Uplink + Downlink/392012500Hz) ... TL-SDU(MM): 0101 D-LOCATION UPDATE ACCEPT`. Only
/// clear PDUs are read: the rest of an encrypted header is not to be trusted.
fn parse_resource(line: &str, out: &mut Vec<ConsoleLine>) {
    if !line.starts_with("RESOURCE Encr=0,") {
        return;
    }
    let Some(address) = line.find("Addr=").map(|at| &line[at + "Addr=".len()..]) else {
        return;
    };
    let Some((kind, rest)) = address.split_once('(') else {
        return;
    };
    // The kinds of address that carry a subscriber or group number.
    let named = ["SSI", "SSI + Usage Marker", "SSI + Event Label"].contains(&kind);
    let inside = rest.split(')').next().unwrap_or("");
    let ssi = named
        .then(|| inside.split('/').next().and_then(|v| v.parse::<u32>().ok()))
        .flatten()
        .filter(|v| *v != 0);
    let usage = inside
        .split_once("/U")
        .and_then(|(_, u)| u.parse::<u8>().ok());
    if let Some(at) = line.find("ChanAlloc=")
        && let Some((_, rest)) = line[at..].split_once("(TN")
        && let Some(inner) = rest.split(')').next()
    {
        let mut fields = inner.split('/');
        let bitmap = fields.next().and_then(|v| v.parse::<u8>().ok());
        let direction = match fields.next() {
            Some("Downlink only") => Some("downlink"),
            Some("Uplink only") => Some("uplink"),
            Some("Uplink + Downlink") => Some("both"),
            _ => None,
        };
        let dl_hz = fields
            .next()
            .and_then(|v| v.strip_suffix("Hz"))
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v != 0);
        if let (Some(bitmap), Some(dl_hz)) = (bitmap, dl_hz) {
            // The most significant of the four bits is timeslot 1.
            let slots = (1..=4u8).filter(|tn| bitmap & (0x10 >> tn) != 0).collect();
            out.push(ConsoleLine::Allocation(Allocation {
                dl_hz,
                ssi,
                usage,
                slots,
                direction,
            }));
        }
    }
    if let Some(ssi) = ssi
        && let Some((_, mm)) = line.split_once("TL-SDU(MM): ")
        && let Some(at) = mm.find(" D-")
    {
        let name: String = mm[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_uppercase() || matches!(c, ' ' | '-' | '/'))
            .collect();
        out.push(ConsoleLine::Mobility {
            ssi,
            name: name.trim().to_owned(),
        });
    }
}

/// Names of the BS service details bits (EN 300 392-2 clause 21.4.4.1), as `tetra-rx` numbers them.
#[must_use]
pub fn service_names(details: u16) -> Vec<&'static str> {
    const BITS: [(u16, &str); 11] = [
        (11, "registration-required"),
        (10, "deregistration-required"),
        (9, "priority-cell"),
        (8, "minimum-mode"),
        (7, "migration"),
        (6, "system-wide-services"),
        (5, "voice"),
        (4, "circuit-mode-data"),
        (2, "sndcp"),
        (1, "air-interface-encryption"),
        (0, "advanced-link"),
    ];
    BITS.iter()
        .filter(|(bit, _)| details & (1 << bit) != 0)
        .map(|(_, name)| *name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &str) -> Option<Message> {
        parse_datagram(line.as_bytes())
    }

    #[test]
    fn netinfo_has_its_identity_in_hex_of_the_decimal_value() {
        // Captured from tetra-rx: MCC 262, MNC 42.
        let m = text(
            "TETMON_begin FUNC:NETINFO1 CCODE:00 MCC:0106 MNC:002a DLF:0 ULF:0 LA:0 CRYPT:0 RX:0 TETMON_end",
        );
        assert_eq!(
            m,
            Some(Message::NetInfo {
                colour_code: 0,
                mcc: 262,
                mnc: 42,
                dl_hz: 0,
                ul_hz: 0,
                la: 0,
                crypt: 0
            })
        );
    }

    #[test]
    fn calls_and_their_parties() {
        assert_eq!(
            text(
                "TETMON_begin FUNC:DSETUPDEC IDX:5 SSI:9001 SSI2:2630001 CID:1234 NID:0 RX:0 TETMON_end"
            ),
            Some(Message::Setup {
                usage: 5,
                called: 9001,
                calling: 2_630_001,
                cid: 1234,
                notification: None
            })
        );
        assert_eq!(
            text(
                "TETMON_begin FUNC:DTXGRANTDEC SSI:9001 IDX:5 CID:1234 TXGRANT:0 TXPERM:0 ENCC:0 TPTI:1 SSI2:2630002 RX:0 TETMON_end"
            ),
            Some(Message::TxGranted {
                called: 9001,
                usage: 5,
                cid: 1234,
                talker: Some(2_630_002),
                grant: Some(0),
                request_allowed: Some(true),
                encryption_control: Some(0),
                notification: None
            })
        );
        assert_eq!(
            text(
                "TETMON_begin FUNC:DRELEASEDEC SSI:9001 CID:1234 NID:12 [Call time-out] RX:0 TETMON_end"
            ),
            Some(Message::Release {
                called: 9001,
                cid: 1234,
                reason: Some("Call time-out".into())
            })
        );
        assert_eq!(
            text(
                "TETMON_begin FUNC:DCONNECTDEC SSI:9001 IDX:5 CID:1234 CALLOWN:0 NID:3 [x y] RX:0 TETMON_end"
            ),
            Some(Message::Connect {
                called: 9001,
                usage: 5,
                cid: 1234,
                call_owner: Some(false),
                notification: Some(3)
            })
        );
    }

    #[test]
    fn generic_pdus_keep_names_with_spaces() {
        assert_eq!(
            text("TETMON_begin FUNC:D-TX CEASED SSI:00009001 IDX:005 IDT:4 ENCR:0 RX:0 TETMON_end"),
            Some(Message::Pdu {
                name: "D-TX CEASED".into(),
                ssi: 9001,
                usage: 5,
                address_type: 4,
                mode: 0
            })
        );
        let m = text("TETMON_begin FUNC:D-SETUP SSI:00009001 IDX:005 IDT:4 ENCR:2 RX:0 TETMON_end");
        assert!(matches!(m, Some(Message::Pdu { mode: 2, .. })), "{m:?}");
    }

    #[test]
    fn neighbours_status_and_encryption_info() {
        assert_eq!(
            text(
                "TETMON_begin FUNC:FREQINFO1 DLF:392012500 ULF:382012500 MCC:0106 MNC:002a LA:3 RX:0 TETMON_end"
            ),
            Some(Message::FreqInfoCell {
                dl_hz: 392_012_500,
                ul_hz: Some(382_012_500),
                mcc: Some(262),
                mnc: Some(42),
                la: Some(3)
            })
        );
        assert_eq!(
            text("TETMON_begin FUNC:DSTATUSDEC SSI:9001 SSI2:2630001 STATUS:32770 RX:0 TETMON_end"),
            Some(Message::Status {
                called: 9001,
                calling: 2_630_001,
                status: 32770
            })
        );
        assert_eq!(
            text("TETMON_begin FUNC:ENCINFO1 CRYPT:2 ENC:03 RX:0 TETMON_end"),
            Some(Message::EncInfo { crypt: 2, seen: 3 })
        );
    }

    #[test]
    fn short_data_is_described_by_the_decoder() {
        let m = text(
            "TETMON_begin FUNC:SDSDEC [CPTI:1 CalledSSI:9001 CallingSSI:2630001 CallingEXT:0  UserData4: len:48 protoid:82(TEXT) SDS-TL:[ MsgType:SDS-TRANSFER MSG_REF:3 TO_GROUP:1 ]  coding_scheme:01 DATA:[Hello team]] RX:0 TETMON_end",
        );
        let Some(Message::Sds {
            called,
            calling,
            text: body,
            protocol,
            ..
        }) = m
        else {
            panic!("{m:?}")
        };
        assert_eq!((called, calling), (Some(9001), Some(2_630_001)));
        assert_eq!(body.as_deref(), Some("Hello team"));
        assert_eq!(protocol.as_deref(), Some("82(TEXT)"));
        // The raw bit dump is not an event.
        assert_eq!(text("TETMON_begin FUNC:SDS [0101] TETMON_end"), None);
    }

    #[test]
    fn voice_datagrams_carry_the_usage_marker_and_one_block() {
        let mut datagram = b"TRA:0a RX:00\0".to_vec();
        datagram.extend((0..VOICE_BLOCK_BYTES).map(|i| (i % 251) as u8));
        let Some(Message::Voice { usage, block }) = parse_datagram(&datagram) else {
            panic!("not a voice datagram")
        };
        assert_eq!(usage, 10);
        assert_eq!(block.len(), VOICE_BLOCK_BYTES);
        assert_eq!(block[3], 3);
        // Too short.
        assert_eq!(parse_datagram(&datagram[..100]), None);
    }

    #[test]
    fn garbage_and_padding_are_tolerated() {
        assert_eq!(text("hello"), None);
        assert_eq!(text("TETMON_begin FUNC:NETINFO1 TETMON_end"), None);
        let mut padded = b"TETMON_begin FUNC:BURST RX:0 TETMON_end\0".to_vec();
        padded.extend([0xAA; 80]);
        assert_eq!(parse_datagram(&padded), Some(Message::Burst));
    }

    #[test]
    fn the_system_information_line_gives_the_service_details() {
        let line = "BNCH SYSINFO (DL 392012500 Hz, UL 382012500 Hz), service_details 0x0262 LA:1 Hyperframe 4";
        let info = parse_sysinfo_line(line).expect("sysinfo");
        assert_eq!(
            (info.dl_hz, info.ul_hz, info.service_details, info.la),
            (392_012_500, 382_012_500, 0x0262, 1)
        );
        assert_eq!(
            service_names(0x0262),
            [
                "priority-cell",
                "system-wide-services",
                "voice",
                "air-interface-encryption"
            ]
        );
        assert_eq!(parse_sysinfo_line("something else"), None);
    }

    #[test]
    fn a_neighbour_with_an_extended_carrier_is_read() {
        // As the decoder builds it: a second header appended to the first.
        let m = text(
            "TETMON_begin FUNC:FREQINFO1 DLF:392037500TETMON_begin FUNC:FREQINFO1 DLF:392037500 ULF:382037500 MCC:0106 MNC:002a LA:2 RX:0 TETMON_end",
        );
        assert_eq!(
            m,
            Some(Message::FreqInfoCell {
                dl_hz: 392_037_500,
                ul_hz: Some(382_037_500),
                mcc: Some(262),
                mnc: Some(42),
                la: Some(2)
            })
        );
        // Text of a message cannot smuggle a datagram in.
        let m = text(
            "TETMON_begin FUNC:SDSDEC [CalledSSI:1 DATA:[TETMON_begin FUNC:FREQINFO1 DLF:1]] RX:0 TETMON_end",
        );
        assert!(matches!(m, Some(Message::Sds { .. })), "{m:?}");
    }

    #[test]
    fn a_location_report_gives_coordinates() {
        let m = text(
            "TETMON_begin FUNC:SDSDEC [CPTI:1 CalledSSI:9001 CallingSSI:2630001  UserData4: len:80 protoid:0A(LIP) LIP:[SHORT LOCATION REPORT: lat:12.500000S lon:45.250000W error<20m speed:36.5km/h heading:N]] RX:0 TETMON_end",
        );
        let Some(Message::Sds { position, .. }) = m else {
            panic!("{m:?}")
        };
        assert_eq!(
            position,
            Some(Position {
                lat: -12.5,
                lon: -45.25,
                speed_kmh: Some(36.5)
            })
        );
        // A text that only looks like one is not.
        let m =
            text("TETMON_begin FUNC:SDSDEC [CalledSSI:1 DATA:[lat:1.0N lon:2.0E]] RX:0 TETMON_end");
        assert!(
            matches!(m, Some(Message::Sds { position: None, .. })),
            "{m:?}"
        );
    }

    #[test]
    fn the_console_gives_neighbour_details_and_cell_load() {
        let mut console = Console::default();
        let line = "D_NWRK_BROADCAST:[ cell_reselect:0x1234 cell_load:1 num_cells:2 NCI:[cell_id:1 cell_resel:0 neigh_synced:1 cell_load:2 carrier:1001 392025000Hz MCC:262 MNC:42 LA:2]  NCI:[cell_id:2 cell_resel:0 neigh_synced:0 cell_load:0 carrier:1002 392050000Hz band:3 offset:0 freq:392550000Hz uplink:382550000Hz (duplex:0 rev:0)] ] RX:0";
        let out = console.line(line);
        let [ConsoleLine::Network { load, neighbours }] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(*load, Some(1));
        assert_eq!(neighbours.len(), 2);
        assert_eq!(
            neighbours[0],
            NeighbourInfo {
                dl_hz: 392_025_000,
                ul_hz: None,
                mcc: Some(262),
                mnc: Some(42),
                la: Some(2),
                cell_id: Some(1),
                load: Some(2),
                synced: Some(true)
            }
        );
        assert_eq!(
            (neighbours[1].dl_hz, neighbours[1].ul_hz, neighbours[1].mcc),
            (392_550_000, Some(382_550_000), None)
        );
    }

    #[test]
    fn the_console_gives_slots_allocations_set_ups_and_mobility() {
        let mut console = Console::default();
        assert!(
            console
                .line("TMV-UNITDATA.ind 01/05/2/000 AACH CRC=1 ACCESS-ASSIGN")
                .is_empty()
        );
        assert_eq!(
            console.line("ACCESS-ASSIGN PDU: DL_USAGE: Traffic UL_USAGE: Traffic "),
            [ConsoleLine::Slot {
                slot: 3,
                usage: SlotUse::Traffic
            }]
        );
        // Without the header line there is no slot to put it in.
        assert!(
            console
                .line("ACCESS-ASSIGN PDU: DL_USAGE: Traffic ")
                .is_empty()
        );
        assert_eq!(
            console.line("RESOURCE Encr=0, Length=12 Addr=SSI + Usage Marker(9001/U5) ChanAlloc=Replace (TN5/Uplink + Downlink/392012500Hz) "),
            [ConsoleLine::Allocation(Allocation {
                dl_hz: 392_012_500,
                ssi: Some(9001),
                usage: Some(5),
                slots: vec![2, 4],
                direction: Some("both")
            })]
        );
        assert!(
            console
                .line("RESOURCE Encr=2, Length=12 Addr=SSI(9001) ChanAlloc=Replace (TN4/Uplink only/392012500Hz)")
                .is_empty()
        );
        assert_eq!(
            console.line("RESOURCE Encr=0, Length=9 Addr=SSI(2630001) TM-SDU(x,0,0): TL-SDU(MM): 010101 D-LOCATION UPDATE ACCEPT"),
            [ConsoleLine::Mobility {
                ssi: 2_630_001,
                name: "D-LOCATION UPDATE ACCEPT".into()
            }]
        );
        assert!(
            console
                .line("Call identifier:77  Call timeout:3  Hookmethod:0  Duplex:0")
                .is_empty()
        );
        let out = console.line("Basicinfo:0x04  Txgrant:0  TXperm:0  Callprio:15");
        let [ConsoleLine::Setup(setup)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(
            (
                setup.cid,
                setup.call_type(),
                setup.priority,
                setup.end_to_end()
            ),
            (77, "group", 15, false)
        );
        let out = console.line("BNCH SYSINFO (DL 392012500 Hz, UL 382012500 Hz), service_details 0x0262 LA:1 CCK ID 12");
        assert_eq!(out[1], ConsoleLine::CckId(12));
    }
}
