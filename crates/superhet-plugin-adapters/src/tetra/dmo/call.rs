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

/// A call with no sign of life for this long is over (occupation and reservation messages come
/// every six frames, about a third of a second).
pub const IDLE_END_MS: u64 = 4_000;
/// Identical short data or status within this window is one message.
const REPEAT_WINDOW_MS: u64 = 5_000;
/// A repeater's downlink not heard for this long lets the uplink set the timing again.
const SLAVE_LOST_MS: u64 = 2_000;
/// How far a burst may be from its expected position, samples.
const TIMING_TOLERANCE: i64 = 32;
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
    /// Layer 2 addresses of the first set-up.
    source: Address,
    destination: Address,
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
        let (Some(to), Some(mine)) = (signalling.destination.value(), self.destination.value())
        else {
            return true;
        };
        // A group call keeps its destination; in an individual call the parties swap.
        to == mine
            || (self.group != Some(true)
                && Some(to) == self.source.value()
                && signalling.source.value() == Some(mine))
    }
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
            message::DISCONNECT => at.map_or_else(Vec::new, |i| {
                self.end_at(i, "release", Some("called party rejected"), now)
            }),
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
                source: signalling.source,
                destination: signalling.destination,
                transmitter: signalling.source,
                src: signalling.source.ssi(),
                talker: None,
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
        call.src = call.src.or(signalling.source.ssi());
        if let Some(talker) = signalling.source.ssi() {
            call.talker = Some(talker);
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
        if let Some(now) = status.get_mut("now").and_then(Value::as_array_mut) {
            for call in &self.active {
                let mut data = call.describe();
                data.insert("started_unix_ms".into(), json!(call.started_unix_ms));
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
