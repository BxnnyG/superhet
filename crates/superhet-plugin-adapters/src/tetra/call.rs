//! What is on the air: the serving cell, its neighbours, the calls with their parties and the
//! messages (SDS, status). Pure state machine fed with what `tetmon` parsed from `tetra-rx`; the
//! caller (`mod.rs`) runs it and decides, from the answer of `voice`, what is played.
//!
//! Calls are keyed by the call identifier of the CMCE PDUs; voice arrives by traffic channel
//! (usage marker) and is attached to the call that carries that marker. A call whose set-up was
//! missed (the receiver tuned in late) starts from its first voice frame.
//!
//! Encryption: a call is flagged when the MAC header of one of its PDUs says the air interface
//! encryption is on. Nothing is decrypted, and the content of such PDUs is not interpreted
//! (`tetra-rx` runs without `-e`), so the parties of an encrypted call are often unknown.

use std::collections::VecDeque;

use serde_json::{Map, Value, json};

use super::survey::{Sighting, SsiKind, Stamp, Survey};
use super::tetmon::{
    Allocation, ConsoleLine, Message, NeighbourInfo, SetupInfo, SlotUse, SysInfo, service_names,
};
use super::timeline::{Content, InCall, Timeline};
use super::voice::Candidate;

/// A call with no sign of life for this long is over (late-entry set-up repeats come more often).
pub const IDLE_END_MS: u64 = 12_000;
/// Without a burst or cell message for this long the receiver has lost the cell.
pub const SYNC_LOST_MS: u64 = 4_000;
/// Length of speech in one traffic slot block (one ETSI speech frame).
pub const VOICE_FRAME_MS: u64 = 60;
/// Usage markers up to this value are not traffic (EN 300 392-2 clause 21.4.7.2).
pub const LAST_CONTROL_USAGE: u32 = 3;
/// Identical SDS or status messages within this window are one message (the cell repeats them).
const REPEAT_WINDOW_MS: u64 = 5_000;
/// Set-up details waiting for their call (the console may be ahead of the datagram).
const MAX_PENDING: usize = 16;
/// An allocated carrier this close to the tuned frequency is the one received (half the carrier
/// spacing).
const CARRIER_TOLERANCE_HZ: u64 = 12_500;

/// An event to publish.
#[derive(Clone, Debug, PartialEq)]
pub struct Emit {
    pub kind: &'static str,
    pub data: Value,
}

/// What to do with one voice block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    /// Decode and play it.
    Play,
    /// The call is encrypted and the instance withholds its audio.
    Withhold,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Cell {
    mcc: u16,
    mnc: u16,
    colour_code: u8,
    la: u16,
    dl_hz: u32,
    ul_hz: u32,
    crypt: u8,
    /// Bit n set: a MAC header with encryption mode n was seen.
    seen: u8,
    services: Option<u16>,
    cck_id: Option<u16>,
}

impl Cell {
    /// Whether `other` is another cell. A carrier or location area not yet known says nothing.
    fn differs(&self, other: &Self) -> bool {
        let both = |a: u32, b: u32| a != 0 && b != 0 && a != b;
        (self.mcc, self.mnc, self.colour_code) != (other.mcc, other.mnc, other.colour_code)
            || both(self.dl_hz, other.dl_hz)
            || both(self.la.into(), other.la.into())
    }

    fn describe(&self) -> Value {
        let mut data = Map::new();
        data.insert("mcc".into(), json!(self.mcc));
        data.insert("mnc".into(), json!(self.mnc));
        data.insert("cc".into(), json!(self.colour_code));
        if self.la != 0 {
            data.insert("la".into(), json!(self.la));
        }
        if self.dl_hz != 0 {
            data.insert("dl_hz".into(), json!(self.dl_hz));
        }
        if self.ul_hz != 0 {
            data.insert("ul_hz".into(), json!(self.ul_hz));
        }
        data.insert(
            "encryption".into(),
            json!(match self.crypt {
                1 => "none",
                2 => "air-interface",
                _ => "unknown",
            }),
        );
        data.insert("encrypted_traffic_seen".into(), json!(self.seen & !1 != 0));
        let modes: Vec<u8> = (1..8).filter(|m| self.seen & (1 << m) != 0).collect();
        if !modes.is_empty() {
            data.insert("encryption_modes".into(), json!(modes));
        }
        if let Some(cck_id) = self.cck_id {
            data.insert("cck_id".into(), json!(cck_id));
        }
        if let Some(services) = self.services {
            data.insert("services".into(), json!(service_names(services)));
        }
        Value::Object(data)
    }
}

/// What else is known about a call; unknown stays absent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Detail {
    call_type: Option<&'static str>,
    priority: Option<u8>,
    duplex: Option<bool>,
    end_to_end: bool,
    encryption_mode: Option<u8>,
    call_owner: Option<bool>,
    tx_grant: Option<u8>,
    tx_request_allowed: Option<bool>,
    encryption_control: Option<u8>,
    notification: Option<u8>,
    carrier_hz: Option<u32>,
    slots: Vec<u8>,
}

impl Detail {
    fn merge(&mut self, news: &Detail) {
        self.call_type = news.call_type.or(self.call_type);
        self.priority = news.priority.or(self.priority);
        self.duplex = news.duplex.or(self.duplex);
        self.end_to_end |= news.end_to_end;
        self.encryption_mode = news.encryption_mode.or(self.encryption_mode);
        self.call_owner = news.call_owner.or(self.call_owner);
        self.tx_grant = news.tx_grant.or(self.tx_grant);
        self.tx_request_allowed = news.tx_request_allowed.or(self.tx_request_allowed);
        self.encryption_control = news.encryption_control.or(self.encryption_control);
        self.notification = news.notification.or(self.notification);
        self.carrier_hz = news.carrier_hz.or(self.carrier_hz);
        if !news.slots.is_empty() {
            self.slots.clone_from(&news.slots);
        }
    }

    fn put(&self, data: &mut Map<String, Value>) {
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                data.insert(key.into(), value);
            }
        };
        put("call_type", self.call_type.map(Value::from));
        put("priority", self.priority.map(Value::from));
        put("duplex", self.duplex.map(Value::from));
        put("end_to_end", self.end_to_end.then_some(Value::Bool(true)));
        put("encryption_mode", self.encryption_mode.map(Value::from));
        put("call_owner", self.call_owner.map(Value::from));
        put("tx_grant", self.tx_grant.map(Value::from));
        put(
            "tx_request_allowed",
            self.tx_request_allowed.map(Value::from),
        );
        put(
            "encryption_control",
            self.encryption_control.map(Value::from),
        );
        put("notification", self.notification.map(Value::from));
        put("carrier_hz", self.carrier_hz.map(Value::from));
        put("slots", (!self.slots.is_empty()).then(|| json!(self.slots)));
    }

    fn setup(info: &SetupInfo) -> Self {
        Self {
            call_type: Some(info.call_type()),
            priority: (info.priority != 0).then_some(info.priority),
            duplex: Some(info.duplex),
            end_to_end: info.end_to_end(),
            ..Self::default()
        }
    }
}

struct Call {
    id: String,
    cid: Option<u32>,
    usage: Option<u32>,
    dst: Option<u32>,
    src: Option<u32>,
    talker: Option<u32>,
    encrypted: bool,
    detail: Detail,
    /// Downlink carrier and timeslots the call was allocated.
    downlink: Option<(u32, Vec<u8>)>,
    /// Parties already counted for this call.
    counted: Vec<u32>,
    started_unix_ms: u64,
    started: u64,
    last_activity: u64,
    voice_frames: u64,
    played_frames: u64,
    withheld_frames: u64,
}

impl Call {
    fn describe(&self) -> Map<String, Value> {
        let mut data = Map::new();
        data.insert("call".into(), json!(self.id));
        let mut put = |key: &str, value: Option<u32>| {
            if let Some(value) = value {
                data.insert(key.into(), json!(value));
            }
        };
        put("cid", self.cid);
        put("usage", self.usage);
        put("dst", self.dst);
        put("src", self.src);
        put("talker", self.talker);
        data.insert("encrypted".into(), json!(self.encrypted));
        self.detail.put(&mut data);
        data
    }

    /// These timeslots of that carrier were given away.
    fn release(&mut self, dl_hz: u32, slots: &[u8]) {
        if let Some((hz, held)) = self.downlink.as_mut()
            && *hz == dl_hz
        {
            held.retain(|s| !slots.contains(s));
        }
    }

    fn muted(&self, mute_encrypted: bool) -> bool {
        mute_encrypted && self.encrypted
    }
}

pub struct Tracker {
    mute_encrypted: bool,
    cell: Option<Cell>,
    announced: Option<Value>,
    survey: Survey,
    /// Load of the serving cell; changes often, so it is status only.
    load: Option<u8>,
    sync_since_unix_ms: Option<u64>,
    /// Set-up details by call identifier, for calls not yet started.
    pending: VecDeque<SetupInfo>,
    active: Vec<Call>,
    calls: u64,
    last: Option<Value>,
    /// Last burst or cell message (monotonic ms) and whether that counted as "in sync" last time.
    last_sync: Option<u64>,
    in_sync: bool,
    /// Short data and status messages seen lately, for repeat suppression.
    recent: VecDeque<(String, u64)>,
    messages: u64,
    dirty: bool,
    timeline: Timeline,
    /// Unix time minus the monotonic clock, ms, from the latest stamp.
    clock: Option<u64>,
    /// The frequency received; allocations on this carrier are what our timeslots carry.
    tuned_hz: Option<u64>,
    /// Where the history began; a move of half a carrier spacing from here is another carrier.
    anchor_hz: Option<u64>,
    /// The host reports every retune, so nothing has to be concluded from the cell.
    live_tuned: bool,
}

impl Tracker {
    #[must_use]
    pub fn new(mute_encrypted: bool) -> Self {
        Self {
            mute_encrypted,
            cell: None,
            announced: None,
            survey: Survey::default(),
            load: None,
            sync_since_unix_ms: None,
            pending: VecDeque::new(),
            active: Vec::new(),
            calls: 0,
            last: None,
            last_sync: None,
            in_sync: false,
            recent: VecDeque::new(),
            messages: 0,
            dirty: false,
            timeline: Timeline::default(),
            clock: None,
            tuned_hz: None,
            anchor_hz: None,
            live_tuned: false,
        }
    }

    /// The frequency the instance was started on. Without one no call is put into a timeslot.
    /// Unless the host reports retunes (`retune`), it is forgotten when the cell changes.
    pub fn set_tuned(&mut self, hz: Option<u64>) {
        self.tuned_hz = hz;
        self.anchor_hz = hz;
    }

    /// The host says where the receiver is now. When that is another carrier, everything read
    /// from the old one goes: its calls end, the timeline, slot readings and allocations are
    /// dropped. Returns the events then.
    pub fn retune(&mut self, hz: u64, now: u64) -> Option<Vec<Emit>> {
        self.live_tuned = true;
        self.tuned_hz = Some(hz);
        self.dirty = true;
        let Some(anchor) = self.anchor_hz else {
            self.anchor_hz = Some(hz);
            return None;
        };
        if anchor.abs_diff(hz) < CARRIER_TOLERANCE_HZ {
            return None;
        }
        self.anchor_hz = Some(hz);
        let mut out = Vec::new();
        while !self.active.is_empty() {
            out.extend(self.end_at(0, "lost", None, now));
        }
        self.pending.clear();
        self.timeline.clear();
        self.survey.retuned();
        Some(out)
    }

    /// Feed one parsed datagram. `now` is monotonic ms, `unix_ms` the wall clock. Voice goes
    /// through `voice`.
    pub fn message(&mut self, message: Message, now: u64, unix_ms: u64) -> Vec<Emit> {
        self.stamp(now, unix_ms);
        let out = self.on_message(message, now, unix_ms);
        self.record(now);
        out
    }

    fn on_message(&mut self, message: Message, now: u64, unix_ms: u64) -> Vec<Emit> {
        let at = Stamp { ms: now, unix_ms };
        match message {
            Message::Burst => {
                self.sync_seen(at);
                self.survey.burst(now);
                Vec::new()
            }
            Message::NetInfo {
                colour_code,
                mcc,
                mnc,
                dl_hz,
                ul_hz,
                la,
                crypt,
            } => {
                self.sync_seen(at);
                let mut cell = Cell {
                    mcc,
                    mnc,
                    colour_code,
                    la,
                    dl_hz,
                    ul_hz,
                    crypt,
                    seen: 0,
                    services: None,
                    cck_id: None,
                };
                // A different cell starts from scratch; the same one keeps what it learned.
                if let Some(old) = &self.cell
                    && !old.differs(&cell)
                {
                    cell.seen = old.seen;
                    cell.services = old.services;
                    cell.cck_id = old.cck_id;
                }
                self.update_cell(cell, at)
            }
            Message::EncInfo { crypt, seen } => {
                self.sync_seen(at);
                match self.cell.clone() {
                    Some(mut cell) => {
                        cell.seen = seen;
                        if crypt != 0 {
                            cell.crypt = crypt;
                        }
                        self.update_cell(cell, at)
                    }
                    None => Vec::new(),
                }
            }
            Message::FreqInfoCell {
                dl_hz,
                ul_hz,
                mcc,
                mnc,
                la,
            } => self.neighbour(
                NeighbourInfo {
                    dl_hz,
                    ul_hz: ul_hz.filter(|v| *v != 0),
                    mcc,
                    mnc,
                    la,
                    ..NeighbourInfo::default()
                },
                at,
            ),
            Message::FreqInfoChannel { dl_hz } => {
                if dl_hz != 0 {
                    self.survey.allocation(
                        Allocation {
                            dl_hz,
                            ..Allocation::default()
                        },
                        at,
                    );
                }
                Vec::new()
            }
            Message::Setup {
                usage,
                called,
                calling,
                cid,
                notification,
            } => self.call_news(
                CallNews {
                    cid: Some(cid),
                    usage: usage_of(usage),
                    dst: Some(called),
                    src: (calling != 0).then_some(calling),
                    detail: Detail {
                        notification,
                        ..Detail::default()
                    },
                    ..CallNews::default()
                },
                at,
            ),
            Message::Connect {
                called,
                usage,
                cid,
                call_owner,
                notification,
            } => self.call_news(
                CallNews {
                    cid: Some(cid),
                    usage: usage_of(usage),
                    dst: Some(called),
                    detail: Detail {
                        call_owner,
                        notification,
                        ..Detail::default()
                    },
                    ..CallNews::default()
                },
                at,
            ),
            Message::TxGranted {
                called,
                usage,
                cid,
                talker,
                grant,
                request_allowed,
                encryption_control,
                notification,
            } => self.call_news(
                CallNews {
                    cid: Some(cid),
                    usage: usage_of(usage),
                    dst: Some(called),
                    talker,
                    detail: Detail {
                        tx_grant: grant,
                        tx_request_allowed: request_allowed,
                        encryption_control,
                        notification,
                        ..Detail::default()
                    },
                    ..CallNews::default()
                },
                at,
            ),
            Message::Release { cid, reason, .. } => {
                let mut out = Vec::new();
                if let Some(i) = self.active.iter().position(|c| c.cid == Some(cid)) {
                    out.extend(self.end_at(i, "release", reason.as_deref(), now));
                }
                out
            }
            Message::Pdu {
                name,
                ssi,
                usage,
                address_type,
                mode,
            } => self.pdu(&name, ssi, usage, address_type, mode, at),
            Message::Status {
                called,
                calling,
                status,
            } => {
                let key = format!("status:{called}:{calling}:{status}");
                if self.repeated(key, now) {
                    return Vec::new();
                }
                self.messages += 1;
                self.note_message(
                    Some(called),
                    (calling != 0).then_some(calling),
                    "status",
                    at,
                );
                let mut data = Map::new();
                data.insert("dst".into(), json!(called));
                if calling != 0 {
                    data.insert("src".into(), json!(calling));
                }
                data.insert("status".into(), json!(status));
                vec![Emit {
                    kind: "tetra.status",
                    data: Value::Object(data),
                }]
            }
            Message::Sds {
                called,
                calling,
                text,
                protocol,
                info,
                position,
            } => {
                let key = format!("sds:{called:?}:{calling:?}:{info}");
                if self.repeated(key, now) {
                    return Vec::new();
                }
                self.messages += 1;
                self.note_message(called, calling, "message", at);
                let mut data = Map::new();
                if let Some(position) = position {
                    data.insert("lat".into(), json!(position.lat));
                    data.insert("lon".into(), json!(position.lon));
                    if let Some(speed) = position.speed_kmh {
                        data.insert("speed_kmh".into(), json!(speed));
                    }
                }
                if let Some(dst) = called {
                    data.insert("dst".into(), json!(dst));
                }
                if let Some(src) = calling {
                    data.insert("src".into(), json!(src));
                }
                if let Some(protocol) = protocol {
                    data.insert("protocol".into(), json!(protocol));
                }
                if let Some(text) = text {
                    data.insert("text".into(), json!(text));
                }
                data.insert("info".into(), json!(info));
                vec![Emit {
                    kind: "tetra.sds",
                    data: Value::Object(data),
                }]
            }
            Message::Voice { .. } => Vec::new(),
        }
    }

    /// Drop what is known about a cell: the channel turned out to carry direct mode.
    pub fn forget_cell(&mut self) {
        self.survey.reset_slots();
        self.dirty |= self.timeline.clear();
        if self.cell.is_none() && !self.survey.has_neighbours() {
            return;
        }
        self.cell = None;
        self.announced = None;
        self.load = None;
        // What the trunked decoder made of a direct mode channel is noise.
        self.survey = Survey::default();
        self.dirty = true;
    }

    /// Something the console said.
    pub fn console(&mut self, line: ConsoleLine, now: u64, unix_ms: u64) -> Vec<Emit> {
        self.stamp(now, unix_ms);
        let out = self.on_console(line, now, unix_ms);
        self.record(now);
        out
    }

    fn on_console(&mut self, line: ConsoleLine, now: u64, unix_ms: u64) -> Vec<Emit> {
        let at = Stamp { ms: now, unix_ms };
        match line {
            ConsoleLine::SysInfo(info) => self.sysinfo(info, now),
            ConsoleLine::CckId(cck_id) => match self.cell.clone() {
                Some(mut cell) => {
                    cell.cck_id = Some(cck_id);
                    self.update_cell(cell, at)
                }
                None => Vec::new(),
            },
            ConsoleLine::Network { load, neighbours } => {
                if load != self.load {
                    self.load = load;
                    self.dirty = true;
                }
                neighbours
                    .into_iter()
                    .flat_map(|n| self.neighbour(n, at))
                    .collect()
            }
            ConsoleLine::Allocation(allocation) => {
                let downlink =
                    allocation.direction != Some("uplink") && !allocation.slots.is_empty();
                // Whoever was given these slots, the calls it is not for are no longer on them,
                // also when its own call is not known (yet).
                if downlink {
                    let usage = allocation.usage.map(u32::from);
                    let ssi = allocation.ssi;
                    for call in &mut self.active {
                        let other_channel =
                            usage.is_some() && call.usage.is_some() && usage != call.usage;
                        let ours = (usage.is_some() && usage == call.usage)
                            || (!other_channel
                                && ssi.is_some()
                                && [call.dst, call.src, call.talker].contains(&ssi));
                        if !ours {
                            call.release(allocation.dl_hz, &allocation.slots);
                        }
                    }
                }
                for i in 0..self.active.len() {
                    let call = &mut self.active[i];
                    let usage = allocation.usage.map(u32::from);
                    let same_usage = usage.is_some() && usage == call.usage;
                    let same_dst = allocation.ssi.is_some() && allocation.ssi == call.dst;
                    if !same_usage && !same_dst {
                        continue;
                    }
                    call.detail.carrier_hz = Some(allocation.dl_hz);
                    if !allocation.slots.is_empty() {
                        call.detail.slots.clone_from(&allocation.slots);
                    }
                    self.dirty = true;
                    // Another usage marker is another traffic channel, whoever is addressed.
                    if downlink && (same_usage || usage.is_none() || call.usage.is_none()) {
                        self.claim(i, allocation.dl_hz, &allocation.slots);
                    }
                }
                self.survey.allocation(allocation, at);
                Vec::new()
            }
            ConsoleLine::Slot { slot, usage } => {
                self.dirty |= self.survey.slot(slot, usage, at);
                Vec::new()
            }
            ConsoleLine::Setup(info) => {
                if let Some(i) = self.active.iter().position(|c| c.cid == Some(info.cid)) {
                    self.apply_setup(i, &info, at);
                } else {
                    if self.pending.len() == MAX_PENDING {
                        self.pending.pop_front();
                    }
                    self.pending.retain(|p| p.cid != info.cid);
                    self.pending.push_back(info);
                }
                Vec::new()
            }
            ConsoleLine::Mobility { ssi, name } => {
                self.survey.pdu(&name, at);
                self.survey.sighting(
                    Sighting {
                        ssi,
                        // Mobility management speaks to one radio, or to a group of them; the
                        // address does not say which.
                        what: Some(&name),
                        ..Sighting::default()
                    },
                    at,
                );
                Vec::new()
            }
        }
    }

    /// Count the parties of an event of the direct mode receiver.
    pub fn observe(&mut self, emit: &Emit, now: u64, unix_ms: u64) {
        let at = Stamp { ms: now, unix_ms };
        let ssi = |key: &str| {
            emit.data
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
        };
        match emit.kind {
            "tetra.call.start" | "tetra.call.end" => {
                let kind = match emit.data.get("call_type").and_then(Value::as_str) {
                    Some("group") => SsiKind::Group,
                    Some("individual") => SsiKind::Subscriber,
                    _ => SsiKind::Unknown,
                };
                let call = emit.kind == "tetra.call.start";
                let (dst, src) = (ssi("dst"), ssi("src"));
                let talker = ssi("talker").filter(|t| Some(*t) != src);
                let encrypted = emit.data.get("encrypted") == Some(&Value::Bool(true));
                for (party, kind, partner, count) in [
                    (dst, kind, talker.or(src), call),
                    (src, SsiKind::Subscriber, dst, call),
                    (talker, SsiKind::Subscriber, dst, true),
                ] {
                    if let Some(party) = party {
                        self.survey.sighting(
                            Sighting {
                                ssi: party,
                                kind,
                                call: count,
                                partner,
                                what: Some("call"),
                                encrypted,
                                ..Sighting::default()
                            },
                            at,
                        );
                    }
                }
            }
            "tetra.sds" => self.note_message(ssi("dst"), ssi("src"), "message", at),
            "tetra.status" => self.note_message(ssi("dst"), ssi("src"), "status", at),
            _ => {}
        }
    }

    fn note_message(&mut self, dst: Option<u32>, src: Option<u32>, what: &str, at: Stamp) {
        for (party, partner) in [(dst, src), (src, dst)] {
            if let Some(ssi) = party {
                self.survey.sighting(
                    Sighting {
                        ssi,
                        message: true,
                        partner,
                        what: Some(what),
                        ..Sighting::default()
                    },
                    at,
                );
            }
        }
        self.dirty = true;
    }

    /// A CMCE PDU the decoder named, with the address of its MAC header.
    fn pdu(
        &mut self,
        name: &str,
        ssi: u32,
        usage: u32,
        address_type: u8,
        mode: u8,
        at: Stamp,
    ) -> Vec<Emit> {
        let mut out = Vec::new();
        let usage = usage_of(usage);
        let addressed = (ssi != 0).then_some(ssi);
        // SSI, SSI and event label, SSI and usage marker; the others are not radios or groups.
        let ssi = (matches!(address_type, 1 | 5 | 6) && ssi != 0).then_some(ssi);
        self.survey.pdu(name, at);
        if let Some(ssi) = ssi {
            self.survey.sighting(
                Sighting {
                    ssi,
                    what: Some(name),
                    encrypted: mode != 0,
                    ..Sighting::default()
                },
                at,
            );
        }
        // Signalling on a call's channel or to its group says it is still on.
        for call in &mut self.active {
            if (usage.is_some() && call.usage == usage) || (ssi.is_some() && call.dst == ssi) {
                call.last_activity = at.ms;
            }
        }
        if mode == 0 {
            return out;
        }
        // The MAC header says the PDU is encrypted: note it for the cell and, when it belongs to
        // a traffic channel, for the call on it.
        if let Some(mut cell) = self.cell.clone() {
            cell.seen |= 1 << mode.min(7);
            out.extend(self.update_cell(cell, at));
        }
        if let Some(usage) = usage {
            out.extend(self.call_news(
                CallNews {
                    usage: Some(usage),
                    dst: addressed,
                    encrypted: true,
                    detail: Detail {
                        encryption_mode: Some(mode),
                        ..Detail::default()
                    },
                    ..CallNews::default()
                },
                at,
            ));
        }
        out
    }

    /// The system information line of the console: the services the cell offers.
    pub fn sysinfo(&mut self, info: SysInfo, now: u64) -> Vec<Emit> {
        let Some(mut cell) = self.cell.clone() else {
            return Vec::new();
        };
        cell.services = Some(info.service_details);
        if info.la != 0 {
            cell.la = info.la;
        }
        if info.dl_hz != 0 {
            cell.dl_hz = info.dl_hz;
            cell.ul_hz = info.ul_hz;
        }
        self.update_cell(
            cell,
            Stamp {
                ms: now,
                unix_ms: 0,
            },
        )
    }

    /// One traffic slot of voice arrived on `usage`. Returns what to do with it and the events it
    /// caused (a call whose set-up was missed starts here).
    pub fn voice(&mut self, usage: u32, now: u64, unix_ms: u64) -> (Voice, Vec<Emit>) {
        self.stamp(now, unix_ms);
        let answer = self.on_voice(usage, now, unix_ms);
        self.record(now);
        answer
    }

    fn on_voice(&mut self, usage: u32, now: u64, unix_ms: u64) -> (Voice, Vec<Emit>) {
        let stamp = Stamp { ms: now, unix_ms };
        self.sync_seen(stamp);
        let mut out = Vec::new();
        let at = match self.active.iter().position(|c| c.usage == Some(usage)) {
            Some(i) => i,
            None => {
                // A set-up that named no traffic channel: the only such call gets this one.
                let unbound: Vec<usize> = self
                    .active
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.usage.is_none())
                    .map(|(i, _)| i)
                    .collect();
                if let [only] = unbound[..] {
                    self.active[only].usage = Some(usage);
                    self.dirty = true;
                    only
                } else {
                    out.extend(self.call_news(
                        CallNews {
                            usage: Some(usage),
                            ..CallNews::default()
                        },
                        stamp,
                    ));
                    self.active
                        .iter()
                        .position(|c| c.usage == Some(usage))
                        .unwrap_or(0)
                }
            }
        };
        let mute = self.mute_encrypted;
        let Some(call) = self.active.get_mut(at) else {
            return (Voice::Play, out);
        };
        call.last_activity = now;
        call.voice_frames += 1;
        if call.muted(mute) {
            call.withheld_frames += 1;
            (Voice::Withhold, out)
        } else {
            (Voice::Play, out)
        }
    }

    /// A voice block was handed to the decoder (so the call has that much audio).
    pub fn played(&mut self, usage: u32) {
        if let Some(call) = self.active.iter_mut().find(|c| c.usage == Some(usage)) {
            call.played_frames += 1;
        }
    }

    /// Time passes; ends calls that went silent and notices a lost cell.
    pub fn tick(&mut self, now: u64) -> Vec<Emit> {
        let sync = self
            .last_sync
            .is_some_and(|at| now.saturating_sub(at) < SYNC_LOST_MS);
        if sync != self.in_sync {
            self.in_sync = sync;
            self.dirty = true;
        }
        if !sync {
            self.sync_since_unix_ms = None;
            self.survey.reset_slots();
        }
        self.survey.tick(now);
        let mut out = Vec::new();
        while let Some(i) = self
            .active
            .iter()
            .position(|c| now.saturating_sub(c.last_activity) >= IDLE_END_MS)
        {
            out.extend(self.end_at(i, "lost", None, now));
        }
        self.record(now);
        if let Some(clock) = self.clock {
            self.timeline.prune(clock + now);
        }
        out
    }

    /// The calls on the air, for the choice of what is heard.
    #[must_use]
    pub fn candidates(&self) -> Vec<Candidate> {
        self.active.iter().map(|c| self.candidate_of(c)).collect()
    }

    /// The call whose voice is on this traffic channel.
    #[must_use]
    pub fn candidate(&self, usage: u32) -> Option<Candidate> {
        self.active
            .iter()
            .find(|c| c.usage == Some(usage))
            .map(|c| self.candidate_of(c))
    }

    fn candidate_of(&self, call: &Call) -> Candidate {
        Candidate {
            call: call.id.clone(),
            dst: call.dst,
            src: call.src,
            talker: call.talker,
            priority: call.detail.priority.unwrap_or(0),
            slots: self.slots_here(call).to_vec(),
            withheld: call.muted(self.mute_encrypted),
        }
    }

    /// The timeslots of the serving carrier the call is known to be on.
    fn slots_here<'a>(&self, call: &'a Call) -> &'a [u8] {
        match (&call.downlink, self.tuned_hz) {
            (Some((dl_hz, slots)), Some(tuned))
                if u64::from(*dl_hz).abs_diff(tuned) < CARRIER_TOLERANCE_HZ =>
            {
                slots
            }
            _ => &[],
        }
    }

    /// Call `i` was given these timeslots; no other call is on them any more.
    fn claim(&mut self, i: usize, dl_hz: u32, slots: &[u8]) {
        for call in &mut self.active {
            call.release(dl_hz, slots);
        }
        if let Some(call) = self.active.get_mut(i) {
            call.downlink = Some((dl_hz, slots.to_vec()));
        }
    }

    /// Take over an allocation that arrived just before the call did.
    fn allocate(&mut self, i: usize, now: u64) {
        let call = &self.active[i];
        if call.downlink.is_none()
            && let Some((dl_hz, slots)) = self.survey.just_allocated(call.usage, call.dst, now)
        {
            self.claim(i, dl_hz, &slots);
        }
    }

    fn stamp(&mut self, now: u64, unix_ms: u64) {
        if unix_ms != 0 {
            self.clock = Some(unix_ms.saturating_sub(now));
        }
    }

    /// Put what the timeslots carry now into the timeline.
    fn record(&mut self, now: u64) {
        let Some(clock) = self.clock else { return };
        let uses = self.survey.slot_uses();
        for (lane, reading) in uses.into_iter().enumerate() {
            let slot = lane as u8 + 1;
            let Some((usage, seen)) = reading.filter(|_| self.in_sync) else {
                self.dirty |= self.timeline.lose(lane);
                continue;
            };
            // Only a slot carrying traffic has a call, and only one that was allocated it.
            let mut on_it = self
                .active
                .iter()
                .filter(|c| usage == SlotUse::Traffic && self.slots_here(c).contains(&slot));
            let call = match (on_it.next(), on_it.next()) {
                (Some(c), None) => Some(InCall {
                    call: c.id.clone(),
                    dst: c.dst,
                    talker: c.talker,
                    encrypted: c.encrypted,
                }),
                _ => None,
            };
            let content = Content {
                slot,
                channel: None,
                usage: usage.name(),
                call,
            };
            self.dirty |= self.timeline.set(lane, content, seen.unix_ms, clock + now);
        }
    }

    /// The adapter is going away.
    pub fn shutdown(&mut self, now: u64) -> Vec<Emit> {
        let mut out = Vec::new();
        while !self.active.is_empty() {
            out.extend(self.end_at(0, "stop", None, now));
        }
        self.record(now);
        out
    }

    /// Whether the status document changed without an event.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// The status document; `tool`, `codec` and `offset_hz` come from the caller.
    #[must_use]
    pub fn status(&self, tool: &Value, codec: &Value, offset_hz: Option<i32>) -> Value {
        let now: Vec<Value> = self
            .active
            .iter()
            .map(|call| {
                let mut data = call.describe();
                data.insert("started_unix_ms".into(), json!(call.started_unix_ms));
                if call.muted(self.mute_encrypted) {
                    data.insert("muted".into(), json!(true));
                }
                Value::Object(data)
            })
            .collect();
        let mut signal = json!({ "sync": self.in_sync });
        if self.in_sync {
            if let Some(since) = self.sync_since_unix_ms {
                signal["sync_since_unix_ms"] = json!(since);
            }
            if let Some(rate) = self.survey.burst_rate() {
                signal["burst_rate"] = json!(rate);
            }
        }
        if self.in_sync
            && let Some(offset) = offset_hz
        {
            signal["offset_hz"] = json!(offset);
        }
        let mut cell = self.cell.as_ref().map(Cell::describe);
        if let (Some(cell), Some(load)) = (cell.as_mut(), self.load.filter(|l| *l != 0)) {
            cell["load"] = json!(load);
        }
        let mut status = json!({
            "tool": tool,
            "codec": codec,
            "signal": signal,
            "cell": cell,
            "now": now,
            "last": self.last,
            "calls": self.calls,
            "messages": self.messages,
            "timeline": self.timeline.describe(),
        });
        if let Some(status) = status.as_object_mut() {
            self.survey.describe(status);
        }
        status
    }

    fn sync_seen(&mut self, at: Stamp) {
        self.last_sync = Some(at.ms);
        if !self.in_sync {
            self.in_sync = true;
            self.dirty = true;
        }
        self.sync_since_unix_ms.get_or_insert(at.unix_ms);
    }

    fn repeated(&mut self, key: String, now: u64) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|(_, at)| now.saturating_sub(*at) > REPEAT_WINDOW_MS)
        {
            self.recent.pop_front();
        }
        if self.recent.iter().any(|(k, _)| *k == key) {
            return true;
        }
        self.recent.push_back((key, now));
        if self.recent.len() > 64 {
            self.recent.pop_front();
        }
        false
    }

    fn update_cell(&mut self, cell: Cell, at: Stamp) -> Vec<Emit> {
        let mut out = Vec::new();
        if let Some(old) = &self.cell
            && old.differs(&cell)
        {
            let new_network = (old.mcc, old.mnc) != (cell.mcc, cell.mnc);
            // Calls and timeslot history belong to the cell that was left.
            while !self.active.is_empty() {
                out.extend(self.end_at(0, "lost", None, at.ms));
            }
            self.pending.clear();
            self.timeline.clear();
            if !self.live_tuned {
                self.tuned_hz = None;
            }
            self.survey.new_cell(new_network);
            self.load = None;
            // In sync since this cell was first heard.
            self.sync_since_unix_ms = (at.unix_ms != 0).then_some(at.unix_ms);
            self.dirty = true;
        }
        let data = cell.describe();
        self.cell = Some(cell);
        if self.announced.as_ref() == Some(&data) {
            return out;
        }
        self.announced = Some(data.clone());
        self.dirty = true;
        out.push(Emit {
            kind: "tetra.cell",
            data,
        });
        out
    }

    fn neighbour(&mut self, info: NeighbourInfo, at: Stamp) -> Vec<Emit> {
        // The serving cell's own carrier is not a neighbour.
        if info.dl_hz == 0
            || (self.cell.as_ref().is_some_and(|c| c.dl_hz == info.dl_hz) && info.mcc.is_none())
        {
            return Vec::new();
        }
        let Some(merged) = self.survey.neighbour(info, at) else {
            return Vec::new();
        };
        self.dirty = true;
        let mut data = merged.describe();
        // Load and synchronisation change often; they are in the status document only.
        data.remove("load");
        data.remove("synced");
        vec![Emit {
            kind: "tetra.neighbour",
            data: Value::Object(data),
        }]
    }

    fn apply_setup(&mut self, i: usize, info: &SetupInfo, at: Stamp) {
        let call = &mut self.active[i];
        let before = call.describe();
        call.detail.merge(&Detail::setup(info));
        call.encrypted |= info.end_to_end();
        if call.describe() != before {
            self.dirty = true;
        }
        self.count_parties(i, at);
    }

    /// Note who takes part in a call, counting each party once per call.
    fn count_parties(&mut self, i: usize, at: Stamp) {
        let call = &mut self.active[i];
        let dst_kind = match call.detail.call_type {
            Some("individual") => SsiKind::Subscriber,
            Some(_) => SsiKind::Group,
            None => SsiKind::Unknown,
        };
        let talker = call.talker.or(call.src);
        for (ssi, kind, partner) in [
            (call.dst, dst_kind, talker),
            (call.src, SsiKind::Subscriber, call.dst),
            (call.talker, SsiKind::Subscriber, call.dst),
        ] {
            let Some(ssi) = ssi else { continue };
            let new = !call.counted.contains(&ssi);
            if new && call.counted.len() < 16 {
                call.counted.push(ssi);
            }
            self.survey.sighting(
                Sighting {
                    ssi,
                    kind,
                    call: new,
                    partner,
                    what: Some("call"),
                    encrypted: call.encrypted,
                    ..Sighting::default()
                },
                at,
            );
        }
    }

    /// News about a call: starts it when it is new, otherwise fills in what it lacked.
    fn call_news(&mut self, mut news: CallNews, stamp: Stamp) -> Vec<Emit> {
        let (now, unix_ms) = (stamp.ms, stamp.unix_ms);
        let mut out = Vec::new();
        if let Some(i) = self.pending.iter().position(|p| Some(p.cid) == news.cid)
            && let Some(info) = self.pending.remove(i)
        {
            news.detail.merge(&Detail::setup(&info));
            news.encrypted |= info.end_to_end();
        }
        let at = self
            .active
            .iter()
            .position(|c| news.cid.is_some() && c.cid == news.cid)
            .or_else(|| {
                news.usage
                    .and_then(|u| self.active.iter().position(|c| c.usage == Some(u)))
            });
        if let Some(i) = at {
            let call = &self.active[i];
            // The same traffic channel with another call identifier: the old call is over.
            if news.cid.is_some() && call.cid.is_some() && call.cid != news.cid {
                out.extend(self.end_at(i, "new-call", None, now));
            } else {
                self.refine(i, &news, now);
                self.allocate(i, now);
                self.count_parties(i, stamp);
                return out;
            }
        }
        self.calls += 1;
        let call = Call {
            id: match news.cid {
                Some(cid) => format!("{unix_ms}-{cid}"),
                None => format!("{unix_ms}-u{}", news.usage.unwrap_or(0)),
            },
            cid: news.cid,
            usage: news.usage,
            dst: news.dst,
            src: news.src,
            talker: news.talker,
            encrypted: news.encrypted,
            detail: news.detail,
            downlink: None,
            counted: Vec::new(),
            started_unix_ms: unix_ms,
            started: now,
            last_activity: now,
            voice_frames: 0,
            played_frames: 0,
            withheld_frames: 0,
        };
        out.push(Emit {
            kind: "tetra.call.start",
            data: Value::Object(call.describe()),
        });
        self.active.push(call);
        self.allocate(self.active.len() - 1, now);
        self.count_parties(self.active.len() - 1, stamp);
        out
    }

    fn refine(&mut self, i: usize, news: &CallNews, now: u64) {
        let call = &mut self.active[i];
        let before = call.describe();
        call.last_activity = now;
        call.cid = call.cid.or(news.cid);
        call.usage = call.usage.or(news.usage);
        call.dst = call.dst.or(news.dst);
        call.src = call.src.or(news.src);
        if news.talker.is_some() {
            call.talker = news.talker;
        }
        if news.encrypted {
            call.encrypted = true;
        }
        call.detail.merge(&news.detail);
        if call.describe() != before {
            self.dirty = true;
        }
    }

    fn end_at(
        &mut self,
        i: usize,
        reason: &'static str,
        detail: Option<&str>,
        now: u64,
    ) -> Vec<Emit> {
        let call = self.active.remove(i);
        let until = if reason == "lost" {
            call.last_activity
        } else {
            now
        };
        let mut data = call.describe();
        data.insert(
            "duration_ms".into(),
            json!(until.saturating_sub(call.started)),
        );
        data.insert("voice_ms".into(), json!(call.voice_frames * VOICE_FRAME_MS));
        data.insert(
            "audio_ms".into(),
            json!(call.played_frames * VOICE_FRAME_MS),
        );
        if call.withheld_frames > 0 {
            data.insert("muted".into(), json!(true));
        }
        data.insert("reason".into(), json!(reason));
        if let Some(detail) = detail.filter(|d| !d.is_empty()) {
            data.insert("detail".into(), json!(detail));
        }
        let data = Value::Object(data);
        self.last = Some(data.clone());
        vec![Emit {
            kind: "tetra.call.end",
            data,
        }]
    }
}

#[derive(Default)]
struct CallNews {
    detail: Detail,
    cid: Option<u32>,
    usage: Option<u32>,
    dst: Option<u32>,
    src: Option<u32>,
    talker: Option<u32>,
    encrypted: bool,
}

/// The usage marker when it names a traffic channel.
fn usage_of(marker: u32) -> Option<u32> {
    (marker > LAST_CONTROL_USAGE && marker < 64).then_some(marker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tetra::survey::NEIGHBOUR_MS;
    use crate::tetra::tetmon::{Console, parse_datagram};

    fn feed(t: &mut Tracker, line: &str, now: u64) -> Vec<Emit> {
        let message = parse_datagram(line.as_bytes()).unwrap_or_else(|| panic!("{line:?}"));
        t.message(message, now, 1_700_000_000_000 + now)
    }

    const SETUP: &str =
        "TETMON_begin FUNC:DSETUPDEC IDX:5 SSI:9001 SSI2:2630001 CID:77 NID:0 RX:0 TETMON_end";
    const NETINFO: &str = "TETMON_begin FUNC:NETINFO1 CCODE:01 MCC:0106 MNC:002a DLF:392012500 ULF:382012500 LA:1 CRYPT:1 RX:0 TETMON_end";

    #[test]
    fn the_cell_is_announced_once_and_again_when_it_changes() {
        let mut t = Tracker::new(true);
        let out = feed(&mut t, NETINFO, 1000);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "tetra.cell");
        let d = &out[0].data;
        assert_eq!(
            (d["mcc"].as_u64(), d["mnc"].as_u64(), d["cc"].as_u64()),
            (Some(262), Some(42), Some(1))
        );
        assert_eq!(d["encryption"], "none");
        assert_eq!(d["dl_hz"], 392_012_500);
        assert!(feed(&mut t, NETINFO, 2000).is_empty());
        let out = t.sysinfo(
            SysInfo {
                dl_hz: 392_012_500,
                ul_hz: 382_012_500,
                service_details: 0x0262,
                la: 1,
            },
            2100,
        );
        assert_eq!(
            out[0].data["services"],
            json!([
                "priority-cell",
                "system-wide-services",
                "voice",
                "air-interface-encryption"
            ])
        );
        // Another cell resets what was learned about the first.
        let other = NETINFO.replace("MNC:002a", "MNC:0001");
        let out = feed(&mut t, &other, 3000);
        assert_eq!(out[0].data["mnc"], 1);
        assert!(out[0].data.get("services").is_none());
    }

    #[test]
    fn a_group_call_from_setup_to_release() {
        let mut t = Tracker::new(true);
        feed(&mut t, NETINFO, 900);
        let out = feed(&mut t, SETUP, 1000);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "tetra.call.start");
        let d = &out[0].data;
        assert_eq!(
            (
                d["dst"].as_u64(),
                d["src"].as_u64(),
                d["usage"].as_u64(),
                d["cid"].as_u64()
            ),
            (Some(9001), Some(2_630_001), Some(5), Some(77))
        );
        assert_eq!(d["encrypted"], false);
        assert_eq!(d["call"], "1700000001000-77");
        // The cell repeats the set-up for late entry.
        assert!(feed(&mut t, SETUP, 4000).is_empty());
        let (action, emits) = t.voice(5, 4100, 0);
        assert_eq!(action, Voice::Play);
        assert!(emits.is_empty());
        t.played(5);
        t.voice(5, 4160, 0);
        t.played(5);
        let out = feed(
            &mut t,
            "TETMON_begin FUNC:DTXGRANTDEC SSI:9001 IDX:5 CID:77 TXGRANT:0 TXPERM:0 ENCC:0 TPTI:1 SSI2:2630002 RX:0 TETMON_end",
            4200,
        );
        assert!(out.is_empty());
        assert!(t.take_dirty());
        assert_eq!(
            t.status(&Value::Null, &Value::Null, None)["now"][0]["talker"],
            2_630_002
        );
        let out = feed(
            &mut t,
            "TETMON_begin FUNC:DRELEASEDEC SSI:9001 CID:77 NID:12 [Call time-out] RX:0 TETMON_end",
            5000,
        );
        assert_eq!(out[0].kind, "tetra.call.end");
        let d = &out[0].data;
        assert_eq!(d["reason"], "release");
        assert_eq!(d["detail"], "Call time-out");
        assert_eq!(
            (
                d["duration_ms"].as_u64(),
                d["voice_ms"].as_u64(),
                d["audio_ms"].as_u64()
            ),
            (Some(4000), Some(120), Some(120))
        );
        assert_eq!(d["talker"], 2_630_002);
        let status = t.status(&Value::Null, &Value::Null, None);
        assert_eq!(status["now"], json!([]));
        assert_eq!(status["calls"], 1);
        assert_eq!(status["last"]["src"], 2_630_001);
    }

    #[test]
    fn voice_without_a_setup_starts_a_call_on_its_traffic_channel() {
        let mut t = Tracker::new(true);
        let (action, emits) = t.voice(9, 1000, 1_700_000_001_000);
        assert_eq!(action, Voice::Play);
        assert_eq!(emits[0].kind, "tetra.call.start");
        assert_eq!(emits[0].data["usage"], 9);
        assert!(emits[0].data.get("cid").is_none());
        // The set-up that arrives later names it.
        let late = SETUP.replace("IDX:5", "IDX:9");
        assert!(feed(&mut t, &late, 2000).is_empty());
        assert_eq!(
            t.status(&Value::Null, &Value::Null, None)["now"][0]["dst"],
            9001
        );
    }

    #[test]
    fn a_setup_without_a_channel_adopts_the_first_voice() {
        let mut t = Tracker::new(true);
        feed(&mut t, &SETUP.replace("IDX:5", "IDX:0"), 1000);
        let (_, emits) = t.voice(12, 1100, 0);
        assert!(emits.is_empty());
        assert_eq!(
            t.status(&Value::Null, &Value::Null, None)["now"][0]["usage"],
            12
        );
    }

    #[test]
    fn encrypted_headers_flag_the_call_and_withhold_its_audio() {
        let mut t = Tracker::new(true);
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        assert_eq!(t.voice(5, 1100, 0).0, Voice::Play);
        // The cell hears of encrypted traffic; the call itself only gets flagged.
        let out = feed(
            &mut t,
            "TETMON_begin FUNC:D-TX GRANTED SSI:00009001 IDX:005 IDT:4 ENCR:1 RX:0 TETMON_end",
            1200,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "tetra.cell");
        assert_eq!(out[0].data["encrypted_traffic_seen"], true);
        assert_eq!(t.voice(5, 1300, 0).0, Voice::Withhold);
        let out = t.tick(1300 + IDLE_END_MS);
        assert_eq!(out[0].data["encrypted"], true);
        assert_eq!(out[0].data["muted"], true);
        assert_eq!(out[0].data["reason"], "lost");
        assert_eq!(out[0].data["audio_ms"], 0);
        // The cell now says encrypted traffic was seen.
        assert_eq!(
            t.status(&Value::Null, &Value::Null, None)["cell"]["encrypted_traffic_seen"],
            true
        );
    }

    #[test]
    fn encrypted_audio_plays_when_withholding_is_off() {
        let mut t = Tracker::new(false);
        feed(
            &mut t,
            "TETMON_begin FUNC:D-SETUP SSI:00009001 IDX:007 IDT:4 ENCR:2 RX:0 TETMON_end",
            1000,
        );
        assert_eq!(t.voice(7, 1100, 0).0, Voice::Play);
    }

    #[test]
    fn another_call_on_the_same_channel_replaces_the_old_one() {
        let mut t = Tracker::new(true);
        feed(&mut t, SETUP, 1000);
        let out = feed(&mut t, &SETUP.replace("CID:77", "CID:78"), 2000);
        assert_eq!(out[0].kind, "tetra.call.end");
        assert_eq!(out[0].data["reason"], "new-call");
        assert_eq!(out[1].kind, "tetra.call.start");
        assert_eq!(out[1].data["cid"], 78);
    }

    #[test]
    fn short_messages_are_events_and_repeats_are_dropped() {
        let mut t = Tracker::new(true);
        let status =
            "TETMON_begin FUNC:DSTATUSDEC SSI:9001 SSI2:2630001 STATUS:32770 RX:0 TETMON_end";
        let out = feed(&mut t, status, 1000);
        assert_eq!(out[0].kind, "tetra.status");
        assert_eq!(out[0].data["status"], 32770);
        assert!(feed(&mut t, status, 2000).is_empty());
        assert_eq!(feed(&mut t, status, 1000 + REPEAT_WINDOW_MS + 1).len(), 1);
        let sds = "TETMON_begin FUNC:SDSDEC [CPTI:1 CalledSSI:9001 CallingSSI:2630001 CallingEXT:0  UserData4: len:48 protoid:82(TEXT) coding_scheme:01 DATA:[Hi]] RX:0 TETMON_end";
        let out = feed(&mut t, sds, 20_000);
        assert_eq!(out[0].kind, "tetra.sds");
        assert_eq!(out[0].data["text"], "Hi");
        assert_eq!(out[0].data["src"], 2_630_001);
    }

    #[test]
    fn neighbours_are_listed_once_and_the_serving_carrier_is_not_one() {
        let mut t = Tracker::new(true);
        feed(&mut t, NETINFO, 900);
        let n = "TETMON_begin FUNC:FREQINFO1 DLF:392037500 ULF:382037500 MCC:0106 MNC:002a LA:2 RX:0 TETMON_end";
        let out = feed(&mut t, n, 1000);
        assert_eq!(out[0].kind, "tetra.neighbour");
        assert_eq!(out[0].data["la"], 2);
        assert!(feed(&mut t, n, 2000).is_empty());
        assert!(
            feed(
                &mut t,
                "TETMON_begin FUNC:FREQINFO1 DLF:392012500 RX:0 TETMON_end",
                3000
            )
            .is_empty()
        );
        assert_eq!(
            t.status(&Value::Null, &Value::Null, None)["neighbours"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn sync_is_lost_when_bursts_stop() {
        let mut t = Tracker::new(true);
        feed(&mut t, "TETMON_begin FUNC:BURST RX:0 TETMON_end", 1000);
        assert!(t.take_dirty());
        assert_eq!(
            t.status(&Value::Null, &Value::Null, Some(120))["signal"],
            json!({"sync": true, "offset_hz": 120, "sync_since_unix_ms": 1_700_000_001_000u64})
        );
        t.tick(2000);
        assert!(!t.take_dirty());
        t.tick(1000 + SYNC_LOST_MS);
        assert!(t.take_dirty());
        assert_eq!(
            t.status(&Value::Null, &Value::Null, Some(120))["signal"],
            json!({"sync": false})
        );
    }

    #[test]
    fn shutdown_closes_open_calls() {
        let mut t = Tracker::new(true);
        feed(&mut t, SETUP, 1000);
        let out = t.shutdown(1100);
        assert_eq!(out[0].data["reason"], "stop");
        assert!(t.shutdown(1200).is_empty());
    }

    fn status(t: &Tracker) -> Value {
        t.status(&Value::Null, &Value::Null, None)
    }

    fn console(t: &mut Tracker, line: &str, now: u64) -> Vec<Emit> {
        let mut reader = Console::default();
        reader
            .line(line)
            .into_iter()
            .flat_map(|l| t.console(l, now, 1_700_000_000_000 + now))
            .collect()
    }

    const NEIGHBOUR: &str = "TETMON_begin FUNC:FREQINFO1 DLF:392037500 ULF:382037500 MCC:0106 MNC:002a LA:2 RX:0 TETMON_end";
    const BROADCAST: &str = "D_NWRK_BROADCAST:[ cell_reselect:0x0000 cell_load:2 num_cells:1 NCI:[cell_id:4 cell_resel:0 neigh_synced:1 cell_load:1 carrier:1001 392037500Hz MCC:262 MNC:42 LA:2] ] RX:0";
    const ALLOCATION: &str = "RESOURCE Encr=0, Length=12 Addr=SSI + Usage Marker(9001/U5) ChanAlloc=Replace (TN4/Uplink + Downlink/392012500Hz) ";

    #[test]
    fn neighbour_details_and_load_come_from_the_console_and_age() {
        let mut t = Tracker::new(true);
        feed(&mut t, NETINFO, 900);
        assert_eq!(feed(&mut t, NEIGHBOUR, 1000).len(), 1);
        assert!(console(&mut t, BROADCAST, 1100).is_empty());
        let doc = status(&t);
        assert_eq!(doc["cell"]["load"], 2);
        let n = &doc["neighbours"][0];
        assert_eq!(
            (n["cell_id"].as_u64(), n["load"].as_u64(), &n["synced"]),
            (Some(4), Some(1), &json!(true))
        );
        assert_eq!(n["last_seen_unix_ms"], 1_700_000_001_100u64);
        t.tick(1100 + NEIGHBOUR_MS);
        assert_eq!(status(&t)["neighbours"], json!([]));
    }

    #[test]
    fn another_cell_drops_neighbours_channels_and_slots() {
        for other in [
            NETINFO.replace("CCODE:01", "CCODE:02"),
            NETINFO.replace("DLF:392012500", "DLF:392062500"),
            NETINFO.replace("LA:1 ", "LA:9 "),
        ] {
            let mut t = Tracker::new(true);
            feed(&mut t, NETINFO, 900);
            feed(&mut t, NEIGHBOUR, 1000);
            console(&mut t, ALLOCATION, 1100);
            feed(&mut t, &other, 2000);
            let doc = status(&t);
            assert_eq!(doc["neighbours"], json!([]), "{other}");
            assert_eq!(doc["channels"], json!([]));
            // The same network: the group is still known.
            assert_eq!(doc["signal"]["sync_since_unix_ms"], 1_700_000_002_000u64);
        }
        // Another network forgets the groups too.
        let mut t = Tracker::new(true);
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        feed(&mut t, &NETINFO.replace("MNC:002a", "MNC:0001"), 2000);
        assert_eq!(status(&t)["ssis"], json!([]));
    }

    #[test]
    fn set_up_details_and_the_channel_complete_a_call() {
        let mut t = Tracker::new(true);
        // The console may be ahead of the datagram or behind it.
        let mut reader = Console::default();
        reader.line("Call identifier:77  Call timeout:3  Hookmethod:0  Duplex:0");
        for line in reader.line("Basicinfo:0x04  Txgrant:0  TXperm:0  Callprio:3") {
            t.console(line, 900, 0);
        }
        let out = feed(&mut t, SETUP, 1000);
        assert_eq!(out[0].data["call_type"], "group");
        assert_eq!(out[0].data["priority"], 3);
        console(&mut t, ALLOCATION, 1100);
        feed(
            &mut t,
            "TETMON_begin FUNC:DTXGRANTDEC SSI:9001 IDX:5 CID:77 TXGRANT:3 TXPERM:1 ENCC:0 TPTI:1 SSI2:2630002 NID:7 [x] RX:0 TETMON_end",
            1200,
        );
        let doc = status(&t);
        let call = &doc["now"][0];
        assert_eq!(call["carrier_hz"], 392_012_500);
        assert_eq!(call["slots"], json!([2]));
        assert_eq!(
            (
                call["tx_grant"].as_u64(),
                &call["tx_request_allowed"],
                call["notification"].as_u64()
            ),
            (Some(3), &json!(false), Some(7))
        );
        // Each party is counted once, however often the call is named.
        let ssis = doc["ssis"].as_array().expect("ssis");
        let entry = |ssi: u64| {
            ssis.iter()
                .find(|e| e["ssi"] == ssi)
                .unwrap_or_else(|| panic!("{ssi}: {ssis:?}"))
        };
        assert_eq!(
            (entry(9001)["kind"].as_str(), entry(9001)["calls"].as_u64()),
            (Some("group"), Some(1))
        );
        assert_eq!(entry(9001)["partner"], 2_630_002);
        assert_eq!(entry(2_630_001)["kind"], "subscriber");
        assert_eq!(entry(2_630_002)["partner"], 9001);
    }

    #[test]
    fn end_to_end_encryption_flags_and_withholds() {
        let mut t = Tracker::new(true);
        feed(&mut t, SETUP, 1000);
        console(&mut t, "nothing", 1000);
        let mut reader = Console::default();
        reader.line("Call identifier:77  Call timeout:3  Hookmethod:0  Duplex:0");
        for line in reader.line("Basicinfo:0x14  Txgrant:0  TXperm:0  Callprio:0") {
            t.console(line, 1100, 0);
        }
        assert_eq!(t.voice(5, 1200, 0).0, Voice::Withhold);
        assert_eq!(status(&t)["now"][0]["end_to_end"], true);
        assert!(status(&t)["now"][0].get("priority").is_none());
    }

    #[test]
    fn named_pdus_keep_calls_alive_and_modes_are_listed() {
        let mut t = Tracker::new(true);
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        let ceased =
            "TETMON_begin FUNC:D-TX CEASED SSI:00009001 IDX:005 IDT:1 ENCR:0 RX:0 TETMON_end";
        feed(&mut t, ceased, 1000 + IDLE_END_MS - 1);
        assert!(t.tick(1000 + IDLE_END_MS).is_empty());
        let doc = status(&t);
        assert_eq!(doc["pdus"][0]["name"], "D-TX CEASED");
        assert!(doc["ssis"].to_string().contains("D-TX CEASED"));
        let out = feed(&mut t, &ceased.replace("ENCR:0", "ENCR:3"), 20_000);
        assert_eq!(out[0].data["encryption_modes"], json!([3]));
        // A management address is not a radio.
        let before = status(&t)["ssis"].as_array().map(Vec::len);
        feed(
            &mut t,
            "TETMON_begin FUNC:D-INFO SSI:00012345 IDX:000 IDT:4 ENCR:0 RX:0 TETMON_end",
            21_000,
        );
        assert_eq!(status(&t)["ssis"].as_array().map(Vec::len), before);
    }

    #[test]
    fn location_and_messages_reach_the_directory() {
        let mut t = Tracker::new(true);
        let out = feed(
            &mut t,
            "TETMON_begin FUNC:SDSDEC [CPTI:1 CalledSSI:9001 CallingSSI:2630001 protoid:0A(LIP) LIP:[SHORT LOCATION REPORT: lat:52.500000N lon:13.400000E error<2m speed: 4.0km/h]] RX:0 TETMON_end",
            1000,
        );
        assert_eq!(out[0].data["lat"], 52.5);
        assert_eq!(out[0].data["speed_kmh"], 4.0);
        let doc = status(&t);
        assert_eq!(doc["ssis"][0]["messages"], 1);
        assert_eq!(doc["ssis"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn direct_mode_events_fill_the_directory() {
        let mut t = Tracker::new(true);
        let call = Emit {
            kind: "tetra.call.start",
            data: json!({"call": "1-dm1", "mode": "dmo", "dst": 9001, "src": 2_630_001, "talker": 2_630_001, "call_type": "group", "encrypted": false}),
        };
        t.observe(&call, 1000, 1_700_000_001_000);
        t.observe(
            &Emit {
                kind: "tetra.status",
                data: json!({"dst": 9001, "src": 2_630_001, "status": 3}),
            },
            2000,
            1_700_000_002_000,
        );
        let doc = status(&t);
        assert_eq!(doc["ssis"].as_array().map(Vec::len), Some(2));
        let group = &doc["ssis"][0];
        assert_eq!(
            (
                group["ssi"].as_u64(),
                group["kind"].as_str(),
                group["calls"].as_u64(),
                group["messages"].as_u64()
            ),
            (Some(9001), Some("group"), Some(1), Some(1))
        );
    }

    #[test]
    fn the_burst_rate_and_sync_time_are_reported() {
        let mut t = Tracker::new(true);
        let burst = "TETMON_begin FUNC:BURST RX:0 TETMON_end";
        for i in 0..200 {
            feed(&mut t, burst, 1000 + i * 20);
        }
        t.tick(5000);
        let signal = &status(&t)["signal"];
        assert_eq!(signal["burst_rate"], 50);
        assert_eq!(signal["sync_since_unix_ms"], 1_700_000_001_000u64);
        t.tick(5000 + SYNC_LOST_MS);
        assert!(status(&t)["signal"].get("sync_since_unix_ms").is_none());
    }

    fn traffic(t: &mut Tracker, slot: u8, now: u64) {
        // One reader for both lines: the slot and its use are printed separately.
        let mut reader = Console::default();
        for now in [now, now + 10] {
            for line in [
                format!(
                    "TMV-UNITDATA.ind 01/05/{}/000 AACH CRC=1 ACCESS-ASSIGN",
                    slot - 1
                ),
                "ACCESS-ASSIGN PDU: DL_USAGE: Traffic UL_USAGE: Traffic".to_owned(),
            ] {
                for line in reader.line(&line) {
                    t.console(line, now, UNIX + now);
                }
            }
        }
    }

    fn allocation(dst: u32, usage: u32, slot: u8) -> String {
        format!(
            "RESOURCE Encr=0, Length=12 Addr=SSI + Usage Marker({dst}/U{usage}) \
             ChanAlloc=Replace (TN{}/Uplink + Downlink/392012500Hz) ",
            // The timeslot bitmap, slot 1 first.
            8 >> (slot - 1)
        )
    }

    fn timeline(t: &Tracker) -> Vec<Value> {
        status(t)["timeline"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    const UNIX: u64 = 1_700_000_000_000;
    const TUNED: u64 = 392_012_500;

    #[test]
    fn a_call_is_in_a_slot_only_when_it_was_allocated_it() {
        let mut t = Tracker::new(true);
        t.set_tuned(Some(TUNED));
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        traffic(&mut t, 2, 1100);
        // Traffic and one call, but nothing says the call is on this slot.
        assert_eq!(timeline(&t).len(), 1);
        assert!(timeline(&t)[0].get("call").is_none());
        assert!(t.candidates()[0].slots.is_empty());
        console(&mut t, &allocation(9001, 5, 2), 1200);
        assert_eq!(t.candidates()[0].slots, [2]);
        let d = timeline(&t);
        assert_eq!(d.len(), 2, "{d:?}");
        assert_eq!(d[0]["to_unix_ms"], UNIX + 1200);
        assert_eq!(d[1]["from_unix_ms"], UNIX + 1200);
        assert_eq!(
            (d[1]["slot"].as_u64(), d[1]["dst"].as_u64()),
            (Some(2), Some(9001))
        );
        assert_eq!(d[1]["encrypted"], false);
        assert!(d[1].get("to_unix_ms").is_none());
        // The slot is given to another call: the first one is no longer on it.
        feed(
            &mut t,
            "TETMON_begin FUNC:DSETUPDEC IDX:6 SSI:9002 SSI2:2630002 CID:78 NID:0 RX:0 TETMON_end",
            1300,
        );
        console(&mut t, &allocation(9002, 6, 2), 1400);
        assert!(t.candidate(5).expect("call").slots.is_empty());
        assert_eq!(timeline(&t).last().expect("segment")["dst"], 9002);
    }

    #[test]
    fn an_allocation_just_before_its_call_is_taken_over_but_not_an_old_one() {
        for (gap, slots) in [(100, vec![3]), (5_000, Vec::new())] {
            let mut t = Tracker::new(true);
            t.set_tuned(Some(TUNED));
            feed(&mut t, NETINFO, 900);
            console(&mut t, &allocation(9001, 5, 3), 1000);
            feed(&mut t, SETUP, 1000 + gap);
            assert_eq!(t.candidates()[0].slots, slots);
        }
    }

    #[test]
    fn a_slot_that_is_not_read_or_a_lost_cell_leaves_a_gap() {
        let mut t = Tracker::new(true);
        t.set_tuned(Some(TUNED));
        feed(&mut t, NETINFO, 900);
        traffic(&mut t, 1, 1000);
        let burst = "TETMON_begin FUNC:BURST RX:0 TETMON_end";
        // Bursts keep arriving but the slot is not read any more.
        for now in (2000..14_000).step_by(1000) {
            feed(&mut t, burst, now);
            t.tick(now);
        }
        let d = timeline(&t);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0]["to_unix_ms"], UNIX + 1010);
        traffic(&mut t, 1, 14_000);
        // No burst: the segment ends where the slot was last read.
        t.tick(14_010 + SYNC_LOST_MS);
        let d = timeline(&t);
        assert_eq!(d.len(), 2);
        assert_eq!(d[1]["from_unix_ms"], UNIX + 14_010);
        assert_eq!(d[1]["to_unix_ms"], UNIX + 14_010);
        // One reading after the gap confirms nothing.
        feed(&mut t, burst, 30_000);
        t.tick(30_000);
        assert_eq!(timeline(&t).len(), 2);
        // Everything ages out.
        t.tick(30_000 + 200_000);
        assert!(timeline(&t).is_empty());
    }

    #[test]
    fn another_cell_ends_the_calls_and_drops_the_history() {
        let mut t = Tracker::new(true);
        t.set_tuned(Some(TUNED));
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        console(&mut t, &allocation(9001, 5, 2), 1050);
        traffic(&mut t, 2, 1100);
        assert_eq!(timeline(&t)[0]["dst"], 9001);
        let out = feed(&mut t, &NETINFO.replace("MNC:002a", "MNC:0001"), 2000);
        assert_eq!(out[0].kind, "tetra.call.end");
        assert_eq!(out[0].data["reason"], "lost");
        assert_eq!(out[1].kind, "tetra.cell");
        assert!(timeline(&t).is_empty());
        assert!(t.candidates().is_empty());
    }

    #[test]
    fn an_allocation_to_a_call_that_is_not_known_frees_the_slot() {
        let mut t = Tracker::new(true);
        t.set_tuned(Some(TUNED));
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        console(&mut t, &allocation(9001, 5, 2), 1100);
        traffic(&mut t, 2, 1200);
        // The set-up of the call that gets the slot next is missed.
        console(&mut t, &allocation(9002, 6, 2), 5000);
        assert!(t.candidate(5).expect("call").slots.is_empty());
        assert!(timeline(&t).last().expect("segment").get("call").is_none());
        // Its voice starts it, and the repeated allocation puts it there.
        t.voice(6, 5100, UNIX + 5100);
        console(&mut t, &allocation(9002, 6, 2), 5200);
        assert_eq!(t.candidate(6).expect("call").slots, [2]);
    }

    #[test]
    fn slots_are_those_of_the_tuned_carrier_not_of_the_main_one() {
        // Tuned 25 kHz above the main carrier, with a small offset of the receiver.
        const TRAFFIC: u64 = 392_037_500;
        for (tuned, expected) in [
            (Some(TRAFFIC + 2_000), vec![3]),
            (Some(TUNED), vec![2]),
            (None, Vec::new()),
        ] {
            let mut t = Tracker::new(true);
            t.set_tuned(tuned);
            feed(&mut t, NETINFO, 900);
            feed(&mut t, SETUP, 1000);
            // First on the main carrier, then on the traffic carrier.
            console(&mut t, &allocation(9001, 5, 2), 1100);
            let first = t.candidates()[0].slots.clone();
            console(
                &mut t,
                &allocation(9001, 5, 3).replace("392012500", "392037500"),
                1200,
            );
            let last = t.candidates()[0].slots.clone();
            match tuned {
                Some(TUNED) => assert_eq!((first, last), (expected, Vec::new())),
                _ => assert_eq!(last, expected),
            }
        }
    }

    /// Main carriers of the cell and of a neighbour, and a traffic carrier of the cell.
    const NEIGHBOUR_HZ: u64 = 392_062_500;
    const TRAFFIC_HZ: u64 = 392_037_500;

    fn allocation_on(hz: u64, dst: u32, usage: u32, slot: u8) -> String {
        allocation(dst, usage, slot).replace("392012500", &hz.to_string())
    }

    /// A call on slot 2 of the carrier `from`, in a tracker that was started on `start`.
    fn on_a_call(start: Option<u64>, from: u64) -> Tracker {
        let mut t = Tracker::new(true);
        t.set_tuned(start);
        assert!(t.retune(from, 800).is_none());
        feed(&mut t, NETINFO, 900);
        feed(&mut t, SETUP, 1000);
        console(&mut t, &allocation_on(from, 9001, 5, 2), 1100);
        traffic(&mut t, 2, 1200);
        assert_eq!(t.candidates()[0].slots, [2]);
        assert!(timeline(&t).iter().any(|s| s["dst"] == 9001));
        t
    }

    #[test]
    fn a_retune_drops_the_old_carrier_and_attributes_the_new_one_at_once() {
        let neighbour = NETINFO
            .replace("LA:1", "LA:2")
            .replace("DLF:392012500", "DLF:392062500");
        for (from, to, netinfo) in [
            // Main carrier to a neighbour's, to a traffic carrier of the cell, and back.
            (TUNED, NEIGHBOUR_HZ, Some(neighbour.as_str())),
            (TUNED, TRAFFIC_HZ, None),
            (TRAFFIC_HZ, TUNED, None),
        ] {
            let mut t = on_a_call(Some(from), from);
            let out = t.retune(to, 2000).expect("another carrier");
            assert_eq!(out[0].kind, "tetra.call.end");
            assert_eq!(out[0].data["reason"], "lost");
            assert!(timeline(&t).is_empty());
            assert!(t.candidates().is_empty());
            assert_eq!(status(&t)["slots"], json!([]));
            assert_eq!(status(&t)["channels"], json!([]));
            if let Some(netinfo) = netinfo {
                feed(&mut t, netinfo, 2100);
            }
            // The cell changing does not forget what the host said.
            feed(&mut t, &SETUP.replace("CID:77", "CID:90"), 2200);
            console(&mut t, &allocation_on(from, 9001, 5, 3), 2300);
            assert!(t.candidates()[0].slots.is_empty(), "the old carrier's");
            console(&mut t, &allocation_on(to, 9001, 5, 4), 2400);
            assert_eq!(t.candidates()[0].slots, [4]);
        }
    }

    #[test]
    fn a_start_without_a_frequency_learns_it_from_the_host_and_fine_tuning_keeps_all() {
        let mut t = on_a_call(None, TUNED);
        assert!(t.retune(TUNED + 2_000, 2000).is_none());
        assert_eq!(t.candidates()[0].slots, [2]);
        // Small steps add up to another carrier.
        assert!(t.retune(TUNED + 12_000, 2100).is_none());
        assert!(t.retune(TUNED + 13_000, 2200).is_some());
    }
}
