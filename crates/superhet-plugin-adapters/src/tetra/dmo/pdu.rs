//! Direct mode PDUs (EN 300 396-3 clause 9; repeater: EN 300 396-4 clause 10; gateway:
//! EN 300 396-5 clause 14). Pure parsers over type-1 bits (one `u8` per bit).

/// Reads fields most significant bit first (EN 300 396-3 clause 9).
#[derive(Clone, Copy)]
pub struct Bits<'a> {
    bits: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    #[must_use]
    pub fn new(bits: &'a [u8]) -> Self {
        Self { bits, at: 0 }
    }

    /// The next `n` (up to 32) bits; `None` past the end.
    pub fn take(&mut self, n: usize) -> Option<u32> {
        let part = self.bits.get(self.at..self.at + n)?;
        self.at += n;
        Some(part.iter().fold(0u32, |acc, &b| (acc << 1) | u32::from(b)))
    }

    pub fn flag(&mut self) -> Option<bool> {
        self.take(1).map(|v| v == 1)
    }

    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.bits.get(self.at..self.at + n)?;
        self.at += n;
        Some(())
    }

    #[must_use]
    pub fn rest(&self) -> &'a [u8] {
        &self.bits[self.at.min(self.bits.len())..]
    }

    #[must_use]
    pub fn position(&self) -> usize {
        self.at
    }
}

/// Communication type (clause 9.3.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Comm {
    #[default]
    Direct,
    Repeater,
    Gateway,
    /// A combined repeater and gateway (DM-REP/GATE).
    RepeaterGateway,
}

impl Comm {
    fn from(value: u32) -> Self {
        match value {
            1 => Self::Repeater,
            2 => Self::Gateway,
            3 => Self::RepeaterGateway,
            _ => Self::Direct,
        }
    }

    #[must_use]
    pub fn via(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Repeater => "repeater",
            Self::Gateway | Self::RepeaterGateway => "gateway",
        }
    }

    #[must_use]
    pub fn through_gateway(self) -> bool {
        matches!(self, Self::Gateway | Self::RepeaterGateway)
    }
}

/// Air interface encryption state (clause 9.3.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encryption {
    #[default]
    Clear,
    /// DM-2-C: everything from the destination address on.
    C,
    /// DM-2-A: DM-SDU and traffic.
    A,
    /// DM-2-B: destination address, DM-SDU and traffic.
    B,
}

impl Encryption {
    fn from(value: u32) -> Self {
        match value {
            1 => Self::C,
            2 => Self::A,
            3 => Self::B,
            _ => Self::Clear,
        }
    }
}

/// SCH/S of a synchronisation burst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sch {
    /// DMAC-SYNC.
    Sync(SyncInfo),
    /// DPRES-SYNC: a repeater's or gateway's presence signal.
    Presence {
        comm: Comm,
        /// 0 free, 1 occupied, 2 reserved, 3 registration (EN 300 396-4 clause 10.3.5).
        state: u8,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncInfo {
    pub comm: Comm,
    /// Master/slave link flag, only with a repeater (or repeater and gateway): true = master.
    pub master_link: Option<bool>,
    /// Channel B (frequency efficient mode).
    pub channel_b: bool,
    /// Timeslot number 1..=4.
    pub tn: u8,
    /// Frame number 1..=18.
    pub fnr: u8,
    pub encryption: Encryption,
}

/// Parse the 60 bits of SCH/S (clauses 9.1.1 and 9.3; EN 300 396-4 clause 10.1). `None` for a
/// system code that is not direct mode (TMO's synchronisation burst uses the same coding) or a
/// reserved value.
#[must_use]
pub fn parse_sch_s(bits: &[u8]) -> Option<Sch> {
    let mut r = Bits::new(bits);
    let system = r.take(4)?;
    if system < 0b1000 {
        return None;
    }
    let pdu = r.take(2)?;
    let comm = Comm::from(r.take(2)?);
    match pdu {
        0 => {
            let link = r.flag()?;
            r.skip(1)?; // gateway generated message flag or reserved
            let usage = r.take(2)?;
            let tn = r.take(2)? as u8 + 1;
            let fnr = r.take(5)? as u8;
            let encryption = Encryption::from(r.take(2)?);
            if !(1..=18).contains(&fnr) {
                return None;
            }
            Some(Sch::Sync(SyncInfo {
                comm,
                master_link: matches!(comm, Comm::Repeater | Comm::RepeaterGateway).then_some(link),
                channel_b: usage == 2,
                tn,
                fnr,
                encryption,
            }))
        }
        1 => {
            // M-DMO flag, 2 + 1 + 2 + 6 bits of repeater or gateway description, master/slave
            // link flag and channel usage precede the channel state in both layouts.
            r.skip(15)?;
            let state = r.take(2)? as u8;
            // Sent by managed direct mode (EN 300 396-10) with another layout.
            if comm == Comm::Direct {
                return None;
            }
            Some(Sch::Presence { comm, state })
        }
        _ => None,
    }
}

/// An address with its type (clauses 9.3.5 and 9.3.27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Address {
    /// True SSI.
    Ssi(u32),
    Pseudo(u32),
    /// Not sent, or not readable because it is encrypted.
    Unknown,
}

impl Address {
    #[must_use]
    pub fn value(self) -> Option<u32> {
        match self {
            Self::Ssi(v) | Self::Pseudo(v) => Some(v),
            Self::Unknown => None,
        }
    }

    #[must_use]
    pub fn ssi(self) -> Option<u32> {
        match self {
            Self::Ssi(v) => Some(v),
            _ => None,
        }
    }
}

/// Message types (clause 9.3.19).
pub mod message {
    pub const RESERVED: u8 = 0;
    pub const SDS_OCCUPIED: u8 = 1;
    pub const TIMING_REQUEST: u8 = 2;
    pub const TIMING_ACK: u8 = 3;
    pub const SETUP: u8 = 8;
    pub const SETUP_PRES: u8 = 9;
    pub const CONNECT: u8 = 10;
    pub const DISCONNECT: u8 = 11;
    pub const CONNECT_ACK: u8 = 12;
    pub const OCCUPIED: u8 = 13;
    pub const RELEASE: u8 = 14;
    pub const TX_CEASED: u8 = 15;
    pub const TX_REQUEST: u8 = 16;
    pub const TX_ACCEPT: u8 = 17;
    pub const PREEMPT: u8 = 18;
    pub const PRE_ACCEPT: u8 = 19;
    pub const REJECT: u8 = 20;
    pub const INFO: u8 = 21;
    pub const SDS_UDATA: u8 = 22;
    pub const SDS_DATA: u8 = 23;
    pub const SDS_ACK: u8 = 24;
    pub const GATEWAY: u8 = 25;
}

/// The MAC header of DMAC-SYNC (SCH/H) or DMAC-DATA with the data after the message type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signalling {
    pub encryption: Encryption,
    /// Repeater or gateway address (10 bits), only in DMAC-SYNC.
    pub via_address: Option<u16>,
    pub destination: Address,
    pub source: Address,
    pub mni: Option<u32>,
    /// `None` when the message type itself is encrypted.
    pub message: Option<u8>,
    /// Message dependent elements and DM-SDU (the first fragment when fragmented).
    pub body: Vec<u8>,
    /// SCH/F slots that follow with the rest.
    pub slots: u8,
    /// Frames in which this message is still to be repeated.
    pub countdown: u8,
}

/// Remove fill bits (clause 8.5.5.2): a one followed by zeros at the end of the block.
fn strip_fill(bits: &[u8]) -> &[u8] {
    match bits.iter().rposition(|&b| b == 1) {
        Some(at) => &bits[..at],
        None => bits,
    }
}

/// Parse the addressing and the message type after the fixed header. `gateway` is the
/// communication type of the transaction.
fn addressed(
    r: &mut Bits<'_>,
    comm: Comm,
    encryption: Encryption,
    out: &mut Signalling,
) -> Option<()> {
    let destination_type = r.take(2)?;
    let mut destination = Address::Unknown;
    if destination_type != 2 {
        let value = r.take(24)?;
        destination = match destination_type {
            0 => Address::Ssi(value),
            1 => Address::Pseudo(value),
            _ => Address::Unknown,
        };
    }
    let source_type = r.take(2)?;
    let mut source = Address::Unknown;
    if source_type != 2 {
        let value = r.take(24)?;
        source = match source_type {
            0 => Address::Ssi(value),
            1 => Address::Pseudo(value),
            _ => Address::Unknown,
        };
    }
    // Direct and repeater operation always carry an MNI; a gateway only with a true address
    // (EN 300 396-5 clause 8.5.2.3).
    if !comm.through_gateway() || destination_type == 0 || source_type == 0 {
        out.mni = Some(r.take(24)?);
    }
    out.destination = if encryption == Encryption::B {
        Address::Unknown
    } else {
        destination
    };
    out.source = source;
    out.message = Some(r.take(5)? as u8);
    Some(())
}

/// DMAC-SYNC, SCH/H block (table 22).
#[must_use]
pub fn parse_sync_block(bits: &[u8], info: &SyncInfo) -> Option<Signalling> {
    let mut r = Bits::new(bits);
    let address = r.take(10)? as u16;
    let fill = r.flag()?;
    let fragmented = r.flag()?;
    let slots = if fragmented { r.take(4)? as u8 } else { 0 };
    let countdown = r.take(2)? as u8;
    let mut out = Signalling {
        encryption: info.encryption,
        via_address: (info.comm != Comm::Direct).then_some(address),
        destination: Address::Unknown,
        source: Address::Unknown,
        mni: None,
        message: None,
        body: Vec::new(),
        slots,
        countdown,
    };
    if info.encryption == Encryption::C {
        // Encrypted from the destination address on; the address types stay in clear but their
        // position depends on the destination address, so nothing more is read.
        return Some(out);
    }
    addressed(&mut r, info.comm, info.encryption, &mut out)?;
    let rest = r.rest();
    out.body = if fill { strip_fill(rest) } else { rest }.to_vec();
    Some(out)
}

/// A PDU of the normal burst (SCH/F or STCH).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Normal {
    Data {
        signalling: Box<Signalling>,
        /// Second half slot stolen (STCH only).
        second_stolen: bool,
        /// The fragment continues in the second half slot (a DMAC-END).
        fragmented: bool,
        null: bool,
    },
    /// DMAC-FRAG (`end` false) or DMAC-END.
    Fragment { end: bool, data: Vec<u8> },
    /// U-plane signalling on the stealing channel.
    UserSignal { second_stolen: bool },
}

/// Parse the type-1 bits of SCH/F or STCH (clauses 9.2.1 to 9.2.4). `comm` comes from the
/// synchronisation burst of the transaction.
#[must_use]
pub fn parse_normal(bits: &[u8], comm: Comm) -> Option<Normal> {
    let mut r = Bits::new(bits);
    match r.take(2)? {
        0 => {
            let fill = r.flag()?;
            let second_stolen = r.flag()?;
            let fragmented = r.flag()?;
            let null = r.flag()?;
            let mut out = Signalling {
                encryption: Encryption::Clear,
                via_address: None,
                destination: Address::Unknown,
                source: Address::Unknown,
                mni: None,
                message: None,
                body: Vec::new(),
                slots: 0,
                countdown: 0,
            };
            if !null {
                out.countdown = r.take(2)? as u8;
                out.encryption = Encryption::from(r.take(2)?);
                if out.encryption != Encryption::C {
                    addressed(&mut r, comm, out.encryption, &mut out)?;
                    let rest = r.rest();
                    out.body = if fill { strip_fill(rest) } else { rest }.to_vec();
                }
            }
            Some(Normal::Data {
                signalling: Box::new(out),
                second_stolen,
                fragmented,
                null,
            })
        }
        1 => {
            let end = r.flag()?;
            let fill = r.flag()?;
            let rest = r.rest();
            Some(Normal::Fragment {
                end,
                data: if fill { strip_fill(rest) } else { rest }.to_vec(),
            })
        }
        3 => Some(Normal::UserSignal {
            second_stolen: r.flag()?,
        }),
        _ => None,
    }
}

/// What a set-up, connect-acknowledge or occupation message says (clause 9.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallInfo {
    /// Circuit mode type; 0 is TETRA speech (clause 9.6.3).
    pub circuit_mode: u8,
    /// `None` when the DM-SDU is encrypted.
    pub end_to_end: Option<bool>,
    pub group: Option<bool>,
}

/// The elements of DM-SETUP, DM-SETUP PRES, DM-CONNECT ACK and DM-OCCUPIED (tables 31, 32,
/// 35 and 36): 21 bits of message dependent elements (circuit mode type after nine bits of flags
/// and power), then the DM-SDU.
#[must_use]
pub fn parse_call_info(body: &[u8], sdu_encrypted: bool) -> Option<CallInfo> {
    let mut r = Bits::new(body);
    r.skip(11)?;
    let circuit_mode = r.take(4)? as u8;
    r.skip(6)?;
    let mut info = CallInfo {
        circuit_mode,
        ..CallInfo::default()
    };
    if !sdu_encrypted {
        info.end_to_end = Some(r.flag()?);
        info.group = Some(r.flag()?);
    }
    Some(info)
}

/// DM-RESERVED (table 27): the reservation time remaining in units of six frames.
#[must_use]
pub fn reservation_time(body: &[u8]) -> Option<u8> {
    let mut r = Bits::new(body);
    r.skip(1)?;
    Some(r.take(6)? as u8)
}

/// DM-DISCONNECT (table 34): why the called party refuses (clause 9.7.7).
#[must_use]
pub fn disconnect_cause(body: &[u8]) -> Option<&'static str> {
    Some(match Bits::new(body).take(4)? {
        1 => "called party does not support end-to-end encryption",
        2 => "called party does not support the service",
        3 => "called party rejected",
        4 => "static cipher key failure",
        5 => "called party rejected, link quality too low",
        6 => "called party requires end-to-end encryption",
        7 => "security parameter mismatch",
        _ => "cause not defined",
    })
}

/// DM-RELEASE (table 37): the release cause (clause 9.7.15, with the values of EN 300 396-4
/// table 4 and EN 300 396-5 table 29) and its extension (9.7.15A, 396-5 table 30).
#[must_use]
pub fn release_cause(body: &[u8]) -> Option<&'static str> {
    let mut r = Bits::new(body);
    Some(match r.take(4)? {
        1 => "pre-emption",
        2 => "released by user",
        3 => "unacceptable service",
        4 => "called party not reachable",
        5 => "called party rejected",
        6 => "pre-emption by gateway",
        7 => "link to repeater not established or failed",
        8 => "link to gateway failed",
        9 => "rejected by gateway",
        10 => "rejected by the network",
        11 => "trunked mode call set-up failed",
        12 => "trunked mode resource lost or call timer expired",
        13 => "transmit authorisation lost",
        14 => "called party is under the same gateway",
        15 => match r.take(5)? {
            0 => "channel occupied by other users",
            1 => "security parameter mismatch",
            2 => "called party busy",
            3 => "unknown TETRA identity",
            4 => "unknown external identity",
            5 => "called party does not support encryption",
            6 => "called party requires encryption",
            _ => "cause not defined",
        },
        _ => "cause not defined",
    })
}

/// DM-INFO (table 44): the calling party's MNI and SSI (information type 0, and 2 through a
/// gateway).
#[must_use]
pub fn info_calling_party(body: &[u8]) -> Option<(u32, u32)> {
    let mut r = Bits::new(body);
    matches!(r.take(3)?, 0 | 2).then_some(())?;
    Some((r.take(24)?, r.take(24)?))
}

/// The gateway message subtype of a gateway specific message (EN 300 396-5 clause 14.6.1);
/// 3 is DM-GRELEASE.
#[must_use]
pub fn gateway_subtype(body: &[u8]) -> Option<u8> {
    Bits::new(body).take(5).map(|v| v as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_causes_of_all_three_parts() {
        let cause = |bits: &str| {
            let bits: Vec<u8> = bits.bytes().map(|b| b - b'0').collect();
            release_cause(&bits)
        };
        assert_eq!(cause("0010"), Some("released by user"));
        assert_eq!(
            cause("0111"),
            Some("link to repeater not established or failed")
        );
        assert_eq!(cause("1000"), Some("link to gateway failed"));
        assert_eq!(
            cause("1110"),
            Some("called party is under the same gateway")
        );
        assert_eq!(cause("111100000"), Some("channel occupied by other users"));
        assert_eq!(cause("111100010"), Some("called party busy"));
        assert_eq!(cause("1111"), None);
    }

    #[test]
    fn a_presence_signal_of_communication_type_00_is_ignored() {
        let sch_s = |comm: [u8; 2]| {
            let mut bits = vec![1, 1, 0, 0, 0, 1, comm[0], comm[1]];
            bits.resize(60, 0);
            parse_sch_s(&bits)
        };
        assert!(sch_s([0, 0]).is_none());
        assert!(matches!(sch_s([0, 1]), Some(Sch::Presence { .. })));
    }
}
