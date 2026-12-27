//! Direct mode call and message state. Pure: fed with parsed messages and traffic slots, it
//! keeps one call per DM channel, the slot timing of its traffic and its colour code, and says
//! which events to publish.
//!
//! A call is a conversation: the set-up starts it, later transmissions of the same parties
//! (changeover, pre-emption) stay in it, DM-RELEASE, the end of the reservation or silence end
//! it. A receiver that tunes in late learns of it from DM-OCCUPIED (every sixth frame).

use std::collections::VecDeque;

use serde_json::{Map, Value, json};

use super::burst::{FRAME, SLOT};
use super::pdu::{self, Address, Comm, Encryption, Signalling, SyncInfo, message};
use super::sds::{self, ShortData};
use crate::tetra::call::{Emit, VOICE_FRAME_MS, Voice};
use crate::tetra::timeline::{Content, InCall, Timeline};
use crate::tetra::voice::Candidate;

/// A call with no sign of life for this long is over (occupation and reservation messages come
/// every six frames, about a third of a second).
pub const IDLE_END_MS: u64 = 4_000;
/// Identical short data or status within this window is one message.
const REPEAT_WINDOW_MS: u64 = 5_000;
/// A repeater's downlink not heard for this long lets the uplink set the timing again.
const SLAVE_LOST_MS: u64 = 2_000;
/// How far a burst may be from its expected position, samples.
pub const TIMING_TOLERANCE: i64 = 32;
/// A traffic burst this much weaker than the call's synchronisation bursts is noise.
const MIN_LEVEL: f32 = 0.25;
/// A presence signal is shown for this long.
const PRESENCE_MS: u64 = 15_000;

/// Where slot 1 of a frame was, from a synchronisation burst.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Position of a burst in slot 1.
    pub slot1: i64,
    /// Frame number of that slot.
    pub fnr: u8,
}

impl Timing {
    #[must_use]
    pub fn new(t0: i64, info: &SyncInfo) -> Self {
        Self {
            slot1: t0 - i64::from(info.tn - 1) * SLOT,
            fnr: info.fnr,
        }
    }

    /// The frame number when `t0` is a burst in slot 1.
    #[must_use]
    pub fn traffic_frame(&self, t0: i64) -> Option<u8> {
        let frames = (t0 - self.slot1 + FRAME / 2).div_euclid(FRAME);
        let residual = t0 - self.slot1 - frames * FRAME;
        (residual.abs() <= TIMING_TOLERANCE)
            .then(|| (i64::from(self.fnr) - 1 + frames).rem_euclid(18) as u8 + 1)
    }
}

/// What a message came in, beyond its content.
#[derive(Clone, Copy, Debug)]
pub struct Context {
    pub channel_b: bool,
    pub comm: Comm,
    pub master_link: Option<bool>,
    /// Only a synchronisation burst sets the timing and the colour code.
    pub timing: Option<Timing>,
    pub level: f32,
}

struct Call {
    id: String,
    channel_b: bool,
    comm: Comm,
    via_address: Option<u16>,
    mni: Option<u32>,
    /// Called party of the first set-up.
    destination: Address,
    /// Layer 2 addresses known for the two ends: the one that set the call up and the called
    /// one. An individual call may use a pseudo SSI for either (clause 8.5.2.1.1).
    callers: Vec<Address>,
    called: Vec<Address>,
    /// Layer 2 source of the latest set-up or occupation message: the master, whose talker is
    /// shown.
    master: Address,
    /// Layer 2 source of the current transmission.
    transmitter: Address,
    src: Option<u32>,
    talker: Option<u32>,
    group: Option<bool>,
    encryption: Encryption,
    end_to_end: bool,
    circuit_mode: u8,
    /// Position of the last traffic burst taken.
    last_slot: i64,
    /// Colour code of the traffic; `None` when it cannot be computed.
    colour: Option<u32>,
    timing: Option<Timing>,
    transmitting: bool,
    slave_seen: Option<u64>,
    level: f32,
    started_unix_ms: u64,
    started: u64,
    last_activity: u64,
    voice_frames: u64,
    played_frames: u64,
    withheld_frames: u64,
}

impl Call {
    fn encrypted(&self) -> bool {
        self.encryption != Encryption::Clear || self.end_to_end
    }

    fn describe(&self) -> Map<String, Value> {
        let mut data = Map::new();
        data.insert("call".into(), json!(self.id));
        data.insert("mode".into(), json!("dmo"));
        data.insert("via".into(), json!(self.comm.via()));
        put_via(&mut data, self.comm, self.via_address);
        put_mni(&mut data, self.mni);
        for (key, value) in [
            ("dst", self.destination.ssi()),
            ("src", self.src),
            ("talker", self.talker),
        ] {
            if let Some(value) = value {
                data.insert(key.into(), json!(value));
            }
        }
        if let Some(group) = self.group {
            data.insert(
                "call_type".into(),
                json!(if group { "group" } else { "individual" }),
            );
        }
        data.insert("encrypted".into(), json!(self.encrypted()));
        if self.end_to_end {
            data.insert("end_to_end".into(), json!(true));
        }
        data
    }

    /// Whether a message with these parties belongs to this call.
    fn same_parties(&self, signalling: &Signalling) -> bool {
        let (to, from) = (signalling.destination, signalling.source);
        let (Some(value), Some(mine)) = (to.value(), self.destination.value()) else {
            return true;
        };
        // A group call keeps its destination. In an individual call the parties swap, and
        // whoever answers a known end may hide behind a new pseudo SSI.
        let answers = |to_end: &[Address], from_end: &[Address]| {
            to_end.contains(&to)
                && (from_end.is_empty()
                    || from_end.contains(&from)
                    || !matches!(from, Address::Ssi(_)))
        };
        let individual =
            || answers(&self.called, &self.callers) || answers(&self.callers, &self.called);
        match self.group {
            Some(true) => value == mine,
            Some(false) => individual(),
            None => value == mine || individual(),
        }
    }

    /// Remember the address the other end sent this message with.
    fn learn(&mut self, signalling: &Signalling) {
        let (to, from) = (signalling.destination, signalling.source);
        if from.value().is_none() {
            return;
        }
        let end = if self.called.contains(&to) {
            &mut self.callers
        } else if self.callers.contains(&to) {
            &mut self.called
        } else {
            return;
        };
        remember(end, from);
    }
}

/// "A" or "B": the two channels of the frequency efficient mode.
#[must_use]
pub fn channel_name(channel_b: bool) -> &'static str {
    if channel_b { "B" } else { "A" }
}

/// The amplitude of a burst as dB relative to full scale; `None` while unknown.
#[must_use]
pub fn level_dbfs(level: f32) -> Option<i32> {
    (level.is_finite() && level > 0.0).then(|| (20.0 * level.log10()).round() as i32)
}

fn remember(end: &mut Vec<Address>, address: Address) {
    if !end.contains(&address) && end.len() < 8 {
        end.push(address);
    }
}

fn known(address: Address) -> Vec<Address> {
    address.value().map(|_| address).into_iter().collect()
}

fn put_via(data: &mut Map<String, Value>, comm: Comm, address: Option<u16>) {
    if let Some(address) = address {
        let key = if comm.through_gateway() {
            "gateway_address"
        } else {
            "repeater_address"
        };
        data.insert(key.into(), json!(address));
    }
}

fn put_mni(data: &mut Map<String, Value>, mni: Option<u32>) {
    if let Some(mni) = mni {
        data.insert("mcc".into(), json!(mni >> 14));
        data.insert("mnc".into(), json!(mni & 0x3fff));
    }
}

#[derive(Clone, Copy)]
struct Presence {
    comm: Comm,
    state: u8,
    address: Option<u16>,
    mni: Option<u32>,
    seen: u64,
}

pub struct Tracker {
    mute_encrypted: bool,
    active: Vec<Call>,
    calls: u64,
    messages: u64,
    last: Option<Value>,
    presence: Option<Presence>,
    recent: VecDeque<(String, u64)>,
    dirty: bool,
    timeline: Timeline,
    /// Unix time minus the monotonic clock, ms.
    clock: u64,
}

impl Tracker {
    #[must_use]
    pub fn new(mute_encrypted: bool) -> Self {
        Self {
            mute_encrypted,
            active: Vec::new(),
            calls: 0,
            messages: 0,
            last: None,
            presence: None,
            recent: VecDeque::new(),
            dirty: false,
            timeline: Timeline::default(),
            clock: 0,
        }
    }

    /// A repeater's or gateway's presence signal.
    pub fn presence(
        &mut self,
        comm: Comm,
        state: u8,
        address: Option<u16>,
        mni: Option<u32>,
        now: u64,
    ) {
        if self
            .presence
            .is_none_or(|p| (p.comm, p.state, p.address, p.mni) != (comm, state, address, mni))
        {
            self.dirty = true;
        }
        self.presence = Some(Presence {
            comm,
            state,
            address,
            mni,
            seen: now,
        });
    }

    /// A signalling message (from either burst type, reassembled when it was fragmented).
    pub fn signalling(
        &mut self,
        signalling: &Signalling,
        context: Context,
        now: u64,
        unix_ms: u64,
    ) -> Vec<Emit> {
        self.clock = unix_ms.saturating_sub(now);
        let out = self.on_signalling(signalling, context, now, unix_ms);
        self.record(now);
        out
    }

    fn on_signalling(
        &mut self,
        signalling: &Signalling,
        context: Context,
        now: u64,
        unix_ms: u64,
    ) -> Vec<Emit> {
        let at = self
            .active
            .iter()
            .position(|c| c.channel_b == context.channel_b);
        let encrypted = signalling.encryption != Encryption::Clear;
        let Some(kind) = signalling.message else {
            // DM-2-C: nothing but the fact of an encrypted transaction is readable.
            return match context.timing {
                Some(_) => self.transaction(signalling, context, None, now, unix_ms),
                None => Vec::new(),
            };
        };
        match kind {
            message::SETUP | message::SETUP_PRES | message::CONNECT_ACK | message::OCCUPIED => {
                let info = pdu::parse_call_info(&signalling.body, encrypted);
                self.transaction(signalling, context, info, now, unix_ms)
            }
            message::RELEASE => {
                let detail = (!encrypted)
                    .then(|| pdu::release_cause(&signalling.body))
                    .flatten();
                at.map_or_else(Vec::new, |i| self.end_at(i, "release", detail, now))
            }
            message::DISCONNECT => {
                let detail = (!encrypted)
                    .then(|| pdu::disconnect_cause(&signalling.body))
                    .flatten()
                    .unwrap_or("called party rejected");
                at.map_or_else(Vec::new, |i| self.end_at(i, "release", Some(detail), now))
            }
            message::TX_CEASED => {
                if let Some(i) = at {
                    self.active[i].transmitting = false;
                    self.active[i].last_activity = now;
                }
                Vec::new()
            }
            message::RESERVED => {
                let Some(i) = at else {
                    return Vec::new();
                };
                self.active[i].transmitting = false;
                self.active[i].last_activity = now;
                if pdu::reservation_time(&signalling.body) == Some(0) {
                    self.end_at(i, "release", Some("reservation ended"), now)
                } else {
                    Vec::new()
                }
            }
            message::INFO => {
                if !encrypted
                    && let Some(i) = at
                    && let Some((_, ssi)) = pdu::info_calling_party(&signalling.body)
                {
                    let call = &mut self.active[i];
                    call.talker = Some(ssi);
                    let master = call.master;
                    if call.callers.contains(&master) {
                        remember(&mut call.callers, Address::Ssi(ssi));
                    } else if call.called.contains(&master) {
                        remember(&mut call.called, Address::Ssi(ssi));
                    }
                    call.src = call.src.or(Some(ssi));
                    call.last_activity = now;
                    self.dirty = true;
                }
                Vec::new()
            }
            message::SDS_UDATA | message::SDS_DATA => self.short_data(signalling, context, now),
            message::GATEWAY => {
                if pdu::gateway_subtype(&signalling.body) == Some(3)
                    && let Some(i) = at
                {
                    return self.end_at(i, "release", Some("released by gateway"), now);
                }
                Vec::new()
            }
            _ => {
                // Random access, timing and response messages: the channel is alive.
                if let Some(i) = at {
                    self.active[i].last_activity = now;
                    if kind == message::CONNECT {
                        self.active[i].learn(signalling);
                    }
                }
                Vec::new()
            }
        }
    }

    /// A message that starts a call or a transmission of it.
    fn transaction(
        &mut self,
        signalling: &Signalling,
        context: Context,
        info: Option<pdu::CallInfo>,
        now: u64,
        unix_ms: u64,
    ) -> Vec<Emit> {
        let mut out = Vec::new();
        let mut at = self
            .active
            .iter()
            .position(|c| c.channel_b == context.channel_b);
        if let Some(i) = at
            && !self.active[i].same_parties(signalling)
        {
            out.extend(self.end_at(i, "new-call", None, now));
            at = None;
        }
        let new = at.is_none();
        let i = at.unwrap_or_else(|| {
            self.calls += 1;
            self.active.push(Call {
                id: format!("{unix_ms}-dm{}", self.calls),
                channel_b: context.channel_b,
                comm: context.comm,
                via_address: signalling.via_address,
                mni: signalling.mni,
                destination: signalling.destination,
                callers: known(signalling.source),
                called: known(signalling.destination),
                master: signalling.source,
                transmitter: signalling.source,
                src: signalling.source.ssi(),
                talker: signalling.source.ssi(),
                group: None,
                encryption: signalling.encryption,
                end_to_end: false,
                circuit_mode: 0,
                colour: None,
                last_slot: i64::MIN / 2,
                timing: None,
                transmitting: false,
                slave_seen: None,
                level: 0.0,
                started_unix_ms: unix_ms,
                started: now,
                last_activity: now,
                voice_frames: 0,
                played_frames: 0,
                withheld_frames: 0,
            });
            self.active.len() - 1
        });
        let call = &mut self.active[i];
        let before = call.describe();
        call.last_activity = now;
        call.encryption = signalling.encryption;
        call.comm = context.comm;
        call.via_address = signalling.via_address.or(call.via_address);
        call.mni = signalling.mni.or(call.mni);
        if signalling.destination.ssi().is_some() && call.destination.ssi().is_none() {
            call.destination = signalling.destination;
        }
        if let Some(info) = info {
            call.circuit_mode = info.circuit_mode;
            call.end_to_end = info.end_to_end.unwrap_or(call.end_to_end);
            call.group = info.group.or(call.group);
        }
        call.learn(signalling);
        // An answer from the called party does not make it the caller.
        if signalling.source.ssi() != call.destination.ssi() {
            call.src = call.src.or(signalling.source.ssi());
        }
        // A new master behind a pseudo SSI is unknown until DM-INFO names it.
        if signalling.source.value().is_some() && signalling.source != call.master {
            call.master = signalling.source;
            call.talker = signalling.source.ssi();
        }
        // Through a repeater both links may be audible: keep to its downlink.
        let preferred = match context.master_link {
            Some(false) => {
                call.slave_seen = Some(now);
                true
            }
            Some(true) => call
                .slave_seen
                .is_none_or(|at| now.saturating_sub(at) > SLAVE_LOST_MS),
            None => true,
        };
        if preferred && let Some(timing) = context.timing {
            call.timing = Some(timing);
            call.level = context.level;
            call.transmitting = true;
            call.transmitter = signalling.source;
            // The traffic is scrambled with the colour code of this burst's addresses
            // (clause 8.2.4). With DM-2-C the source is replaced by an encrypted identity.
            let network = if context.comm == Comm::Direct {
                signalling.mni
            } else {
                signalling.via_address.map(u32::from)
            };
            call.colour = match (network, signalling.source.value()) {
                (Some(network), Some(source)) if signalling.encryption != Encryption::C => {
                    Some(super::coding::colour_code(network, source))
                }
                _ => None,
            };
        }
        if new {
            out.push(Emit {
                kind: "tetra.call.start",
                data: Value::Object(call.describe()),
            });
            self.dirty = true;
        } else if call.describe() != before {
            self.dirty = true;
        }
        out
    }

    fn short_data(&mut self, signalling: &Signalling, context: Context, now: u64) -> Vec<Emit> {
        let mut data = Map::new();
        if let Some(dst) = signalling.destination.ssi() {
            data.insert("dst".into(), json!(dst));
        }
        let mut src = signalling.source.ssi();
        let mut kind = "tetra.sds";
        if signalling.encryption != Encryption::Clear {
            data.insert("encrypted".into(), json!(true));
            data.insert("info".into(), json!("encrypted short data (not decrypted)"));
        } else {
            match sds::parse(&signalling.body) {
                Some(ShortData::Status { status, calling }) => {
                    if !data.contains_key("dst") {
                        return Vec::new();
                    }
                    src = src.or(calling);
                    kind = "tetra.status";
                    data.insert("status".into(), json!(status));
                }
                Some(ShortData::Data {
                    protocol,
                    text,
                    info,
                    calling,
                }) => {
                    src = src.or(calling);
                    if let Some(protocol) = protocol {
                        data.insert("protocol".into(), json!(format!("0x{protocol:02x}")));
                    }
                    if let Some(text) = text {
                        data.insert("text".into(), json!(text));
                    }
                    data.insert("info".into(), json!(info));
                }
                None => {
                    data.insert("info".into(), json!("short data in a form not decoded"));
                }
            }
        }
        if let Some(src) = src {
            data.insert("src".into(), json!(src));
        }
        data.insert("mode".into(), json!("dmo"));
        data.insert("via".into(), json!(context.comm.via()));
        put_via(&mut data, context.comm, signalling.via_address);
        let data = Value::Object(data);
        // Keyed without the repeater's link: both carry the same message.
        let key = format!("{kind}:{data}:{}", signalling.body.len());
        while self
            .recent
            .front()
            .is_some_and(|(_, at)| now.saturating_sub(*at) > REPEAT_WINDOW_MS)
        {
            self.recent.pop_front();
        }
        if self.recent.iter().any(|(k, _)| *k == key) {
            return Vec::new();
        }
        self.recent.push_back((key, now));
        if self.recent.len() > 64 {
            self.recent.pop_front();
        }
        self.messages += 1;
        self.dirty = true;
        vec![Emit { kind, data }]
    }

    /// Is this normal burst in the traffic slot of a transmitting call? Returns the call's
    /// index, colour code and communication type. Frame 18 carries no traffic.
    #[must_use]
    pub fn traffic_slot(&self, t0: i64, level: f32) -> Option<(usize, u32, Comm)> {
        self.active.iter().enumerate().find_map(|(i, call)| {
            let frame = call.timing?.traffic_frame(t0)?;
            let fresh = t0 - call.last_slot > SLOT;
            (frame != 18 && call.transmitting && fresh && level >= call.level * MIN_LEVEL)
                .then_some((i, call.colour?, call.comm))
        })
    }

    /// The context of a message stolen from call `i`'s traffic.
    #[must_use]
    pub fn context_of(&self, i: usize) -> Option<(Context, Address)> {
        let call = self.active.get(i)?;
        Some((
            Context {
                channel_b: call.channel_b,
                comm: call.comm,
                master_link: None,
                timing: None,
                level: call.level,
            },
            call.transmitter,
        ))
    }

    /// One traffic slot of call `i`. `None` when it is not speech (circuit mode data).
    /// `audible` is false for a slot with a stolen half, which the channel decoder cannot take.
    pub fn voice(&mut self, i: usize, t0: i64, audible: bool, now: u64) -> Option<Voice> {
        let mute = self.mute_encrypted;
        let call = self.active.get_mut(i)?;
        call.last_activity = now;
        call.last_slot = t0;
        if call.circuit_mode != 0 {
            return None;
        }
        call.voice_frames += 1;
        if !audible {
            return None;
        }
        if mute && call.encrypted() {
            call.withheld_frames += 1;
            Some(Voice::Withhold)
        } else {
            Some(Voice::Play)
        }
    }

    /// A voice block of call `i` was handed to the decoder.
    pub fn played(&mut self, i: usize) {
        if let Some(call) = self.active.get_mut(i) {
            call.played_frames += 1;
        }
    }

    pub fn tick(&mut self, now: u64) -> Vec<Emit> {
        if self
            .presence
            .is_some_and(|p| now.saturating_sub(p.seen) >= PRESENCE_MS)
        {
            self.presence = None;
            self.dirty = true;
        }
        let mut out = Vec::new();
        while let Some(i) = self
            .active
            .iter()
            .position(|c| now.saturating_sub(c.last_activity) >= IDLE_END_MS)
        {
            out.extend(self.end_at(i, "lost", None, now));
        }
        self.record(now);
        self.timeline.prune(self.clock + now);
        out
    }

    /// The calls on the air, for the choice of what is heard. Speech is in slot 1 of its channel.
    #[must_use]
    pub fn candidates(&self) -> Vec<Candidate> {
        self.active.iter().map(|c| self.candidate_of(c)).collect()
    }

    /// Call `i` as a candidate (the index `traffic_slot` returns).
    #[must_use]
    pub fn candidate(&self, i: usize) -> Option<Candidate> {
        self.active.get(i).map(|c| self.candidate_of(c))
    }

    fn candidate_of(&self, call: &Call) -> Candidate {
        Candidate {
            call: call.id.clone(),
            dst: call.destination.ssi(),
            src: call.src,
            talker: call.talker,
            priority: 0,
            slots: vec![1],
            withheld: self.mute_encrypted && call.encrypted(),
        }
    }

    /// Put what the DM channels carry now into the timeline.
    fn record(&mut self, now: u64) {
        for call in &self.active {
            let content = Content {
                slot: 1,
                channel: Some(channel_name(call.channel_b)),
                usage: if call.transmitting {
                    "traffic"
                } else {
                    "reserved"
                },
                call: Some(InCall {
                    call: call.id.clone(),
                    dst: call.destination.ssi(),
                    talker: call.talker,
                    encrypted: call.encrypted(),
                }),
            };
            self.dirty |= self.timeline.set(
                usize::from(call.channel_b),
                content,
                self.clock + call.last_activity,
                self.clock + now,
            );
        }
    }

    /// The receiver is on another channel: the calls end and the history goes.
    pub fn retune(&mut self, now: u64) -> Vec<Emit> {
        let mut out = Vec::new();
        while !self.active.is_empty() {
            out.extend(self.end_at(0, "lost", None, now));
        }
        self.dirty |= self.timeline.clear();
        out
    }

    pub fn shutdown(&mut self, now: u64) -> Vec<Emit> {
        let mut out = Vec::new();
        while !self.active.is_empty() {
            out.extend(self.end_at(0, "stop", None, now));
        }
        out
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Add what direct mode knows to the status document.
    pub fn describe(&self, status: &mut Value) {
        if let Some(timeline) = status.get_mut("timeline").and_then(Value::as_array_mut) {
            timeline.extend(self.timeline.describe());
        }
        if let Some(now) = status.get_mut("now").and_then(Value::as_array_mut) {
            for call in &self.active {
                let mut data = call.describe();
                data.insert("started_unix_ms".into(), json!(call.started_unix_ms));
                // Status only: the level moves with every burst.
                data.insert("channel".into(), json!(channel_name(call.channel_b)));
                if let Some(level) = level_dbfs(call.level) {
                    data.insert("level_dbfs".into(), json!(level));
                }
                if self.mute_encrypted && call.encrypted() {
                    data.insert("muted".into(), json!(true));
                }
                now.push(Value::Object(data));
            }
        }
        for (key, count) in [("calls", self.calls), ("messages", self.messages)] {
            status[key] = json!(status[key].as_u64().unwrap_or(0) + count);
        }
        if let Some(last) = &self.last {
            status["last"] = last.clone();
        }
        if let Some(presence) = self.presence {
            let mut data = Map::new();
            data.insert("via".into(), json!(presence.comm.via()));
            put_via(&mut data, presence.comm, presence.address);
            put_mni(&mut data, presence.mni);
            data.insert(
                "state".into(),
                json!(match presence.state {
                    1 => "occupied",
                    2 => "reserved",
                    3 => "registration",
                    _ => "free",
                }),
            );
            status["presence"] = Value::Object(data);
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
        self.timeline.advance(self.clock + now);
        self.timeline
            .close(usize::from(call.channel_b), self.clock + until);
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
        if let Some(detail) = detail {
            data.insert("detail".into(), json!(detail));
        }
        let data = Value::Object(data);
        self.last = Some(data.clone());
        self.dirty = true;
        vec![Emit {
            kind: "tetra.call.end",
            data,
        }]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn channel_and_level_are_named() {
        assert_eq!(
            (super::channel_name(false), super::channel_name(true)),
            ("A", "B")
        );
        assert_eq!(super::level_dbfs(0.5), Some(-6));
        assert_eq!(super::level_dbfs(0.0), None);
        assert_eq!(super::level_dbfs(f32::NAN), None);
    }

    use super::*;

    const A: Address = Address::Ssi(100);
    const B: Address = Address::Ssi(200);

    fn say(kind: u8, group: bool, source: Address, destination: Address) -> Signalling {
        // Timing to priority, then end-to-end flag and call type (tables 31 and 35).
        let mut body = vec![0; 26];
        body[22] = u8::from(group);
        Signalling {
            encryption: Encryption::Clear,
            via_address: None,
            destination,
            source,
            mni: Some(1),
            message: Some(kind),
            body,
            slots: 0,
            countdown: 0,
        }
    }

    fn feed(tracker: &mut Tracker, signalling: &Signalling, now: u64) -> Vec<&'static str> {
        let context = Context {
            channel_b: false,
            comm: Comm::Direct,
            master_link: None,
            timing: Some(Timing { slot1: 0, fnr: 1 }),
            level: 1.0,
        };
        let emits = tracker.signalling(signalling, context, now, now);
        emits.iter().map(|e| e.kind).collect()
    }

    fn now_call(tracker: &Tracker) -> Value {
        Value::Object(tracker.active[0].describe())
    }

    #[test]
    fn a_new_master_behind_a_pseudo_ssi_is_unknown_until_dm_info_names_it() {
        let mut tracker = Tracker::new(true);
        let group = Address::Ssi(9001);
        feed(&mut tracker, &say(message::SETUP, true, A, group), 0);
        assert_eq!(now_call(&tracker)["talker"], 100);
        let pseudo = Address::Pseudo(0xabcd);
        assert!(feed(&mut tracker, &say(message::SETUP, true, pseudo, group), 1).is_empty());
        assert!(now_call(&tracker).get("talker").is_none());
        assert_eq!(now_call(&tracker)["src"], 100);
        let mut info = say(message::INFO, true, pseudo, group);
        // Information type 000, then the talking party's TSI (table 44).
        info.body = vec![0; 51];
        for i in 0..24 {
            info.body[27 + i] = u8::from(300u32 >> (23 - i) & 1 == 1);
        }
        feed(&mut tracker, &info, 2);
        assert_eq!(now_call(&tracker)["talker"], 300);
        // Its next occupation message does not forget the name again.
        feed(
            &mut tracker,
            &say(message::OCCUPIED, true, pseudo, group),
            3,
        );
        assert_eq!(now_call(&tracker)["talker"], 300);
    }

    #[test]
    fn an_individual_call_stays_one_call_when_an_end_uses_a_pseudo_ssi() {
        let p = Address::Pseudo(0x1111);
        let q = Address::Pseudo(0x2222);
        // The caller by its own address or a pseudo one, the called party answering with a
        // pseudo one, also learnt from DM-CONNECT.
        for (caller, connect) in [(A, false), (p, false), (p, true)] {
            let mut tracker = Tracker::new(true);
            let start = feed(&mut tracker, &say(message::SETUP, false, caller, B), 0);
            assert_eq!(start, ["tetra.call.start"]);
            if connect {
                assert!(feed(&mut tracker, &say(message::CONNECT, false, q, caller), 1).is_empty());
            } else {
                assert!(feed(&mut tracker, &say(message::SETUP, false, q, caller), 1).is_empty());
            }
            // The caller takes over again, addressing the pseudo SSI.
            assert!(feed(&mut tracker, &say(message::SETUP, false, caller, q), 2).is_empty());
            assert_eq!(tracker.calls, 1);
            assert_eq!(now_call(&tracker)["dst"], 200);
        }
        // Somebody else calling the same party is a new call.
        let mut tracker = Tracker::new(true);
        feed(&mut tracker, &say(message::SETUP, false, A, B), 0);
        let other = say(message::SETUP, false, Address::Ssi(300), B);
        assert_eq!(
            feed(&mut tracker, &other, 1),
            ["tetra.call.end", "tetra.call.start"]
        );
    }

    #[test]
    fn the_dm_channel_has_a_timeline() {
        let mut tracker = Tracker::new(true);
        let group = Address::Ssi(9001);
        feed(&mut tracker, &say(message::SETUP, true, A, group), 100);
        feed(&mut tracker, &say(message::TX_CEASED, true, A, group), 200);
        tracker.tick(200 + IDLE_END_MS);
        let mut status = json!({"timeline": [], "now": [], "calls": 0, "messages": 0});
        tracker.describe(&mut status);
        let d = status["timeline"].as_array().expect("timeline");
        assert_eq!(d.len(), 2, "{d:?}");
        assert_eq!(
            (d[0]["use"].as_str(), d[1]["use"].as_str()),
            (Some("traffic"), Some("reserved"))
        );
        assert_eq!(
            (d[0]["slot"].as_u64(), d[0]["channel"].as_str()),
            (Some(1), Some("A"))
        );
        assert_eq!(d[1]["to_unix_ms"], 200);
    }

    #[test]
    fn a_refused_call_says_why() {
        let mut tracker = Tracker::new(true);
        feed(&mut tracker, &say(message::SETUP_PRES, false, A, B), 0);
        let mut refuse = say(message::DISCONNECT, false, B, A);
        refuse.body = vec![0, 0, 1, 0];
        let context = Context {
            channel_b: false,
            comm: Comm::Direct,
            master_link: None,
            timing: None,
            level: 1.0,
        };
        let emits = tracker.signalling(&refuse, context, 1, 1);
        assert_eq!(
            emits[0].data["detail"],
            "called party does not support the service"
        );
    }
}
