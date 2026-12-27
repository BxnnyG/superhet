//! Calls: who is on the air on which slot, when a call starts and ends, and whether its audio may
//! be played. Pure state machine, fed with what `lines` parsed from `dsd-fme` and with the
//! amount of decoded audio; `mod.rs` runs it.
//!
//! DMR has two time slots that can carry independent calls, so several calls can be active at
//! once; one per slot (`slot` is `None` for the single-channel protocols).

use serde_json::{Map, Value, json};

use super::lines::{Burst, CallInfo, Line, Protocol, Sync};
use super::survey::{Stamp, Survey, target};
use crate::tetra::timeline::{Content, InCall, Timeline};
use crate::tetra::voice::Candidate;

/// A call with no sign of life for this long is over (the transmitter vanished without a
/// terminator).
pub const IDLE_END_MS: u64 = 2000;
/// Audio that arrives this soon after a call ended still belongs to it.
pub const TAIL_MS: u64 = 300;
/// Sample rate of the decoded voice.
pub const VOICE_RATE: u64 = 8000;
/// A slot carries voice this long after its last voice burst (one every 60 ms).
/// A call ends this long after its terminator.
const EOS_GRACE_MS: u64 = 80;
const VOICE_FRESH_MS: u64 = 400;
/// A timeline segment with no burst for this long is over.
const SEGMENT_GAP_MS: u64 = 700;
/// Voice with no link control for this long is shown as traffic of nobody known.
const ANONYMOUS_MS: u64 = 500;
/// Equal readings in a row before a colour code (or RAN) is believed, and before another one
/// replaces it. One badly decoded burst shows on several lines of the log.
const CONFIRM: u8 = 4;
const REPLACE: u8 = 12;

/// A value that is only taken when it keeps coming.
#[derive(Clone, Copy, Default)]
struct Confirmed {
    value: Option<u8>,
    candidate: Option<u8>,
    count: u8,
}

impl Confirmed {
    /// True when the believed value changed.
    fn read(&mut self, reading: Option<u8>) -> bool {
        let Some(reading) = reading else {
            return false;
        };
        if self.candidate == Some(reading) {
            self.count = self.count.saturating_add(1);
        } else {
            (self.candidate, self.count) = (Some(reading), 1);
        }
        let needed = if self.value.is_none() {
            CONFIRM
        } else {
            REPLACE
        };
        if self.value != Some(reading) && self.count >= needed {
            self.value = Some(reading);
            return true;
        }
        false
    }
}

/// What one slot (the only channel of dPMR and NXDN is the first) carries on the air.
#[derive(Clone, Copy, Default)]
struct Air {
    usage: Option<&'static str>,
    seen: Option<(u64, u64)>,
    voice_at: Option<u64>,
    voice_since: Option<u64>,
    /// Bursts that failed their check.
    errors: u64,
    /// Bits of vocoder frames the FEC corrected.
    voice_errors: u64,
}

/// An event to publish.
#[derive(Clone, Debug, PartialEq)]
pub struct Emit {
    pub kind: &'static str,
    pub data: Value,
}

struct Call {
    id: String,
    mode: Option<Protocol>,
    slot: Option<u8>,
    src: Option<u32>,
    dst: Option<u32>,
    group: Option<bool>,
    cc: Option<u8>,
    ran: Option<u8>,
    encrypted: bool,
    algorithm: Option<String>,
    key_id: Option<u8>,
    emergency: bool,
    broadcast: bool,
    ovcm: bool,
    priority: Option<u8>,
    fid: Option<u8>,
    /// Talker alias as received so far; characters still missing are blanks.
    alias: Option<String>,
    errors: u64,
    voice_errors: u64,
    started_unix_ms: u64,
    started: u64,
    last_activity: u64,
    voice_samples: u64,
    muted_samples: u64,
}

impl Call {
    fn describe(&self) -> Map<String, Value> {
        let mut data = Map::new();
        data.insert("call".into(), json!(self.id));
        data.insert(
            "mode".into(),
            json!(self.mode.map_or("unknown", Protocol::name)),
        );
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                data.insert(key.into(), value);
            }
        };
        put("slot", self.slot.map(|v| json!(v)));
        put("src", self.src.map(|v| json!(v)));
        put("dst", self.dst.map(|v| json!(v)));
        put("group", self.group.map(|v| json!(v)));
        put("cc", self.cc.map(|v| json!(v)));
        put("ran", self.ran.map(|v| json!(v)));
        put("algorithm", self.algorithm.clone().map(|v| json!(v)));
        put("key_id", self.key_id.map(|v| json!(v)));
        put("priority", self.priority.map(|v| json!(v)));
        put("fid", self.fid.map(|v| json!(v)));
        put("vendor", self.fid.and_then(vendor).map(|v| json!(v)));
        put("alias", self.alias().map(|v| json!(v)));
        for (key, set) in [
            ("emergency", self.emergency),
            ("broadcast", self.broadcast),
            ("ovcm", self.ovcm),
        ] {
            put(key, set.then_some(Value::Bool(true)));
        }
        data.insert("encrypted".into(), json!(self.encrypted));
        data
    }

    fn alias(&self) -> Option<&str> {
        self.alias
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
    }

    fn summary(&self) -> String {
        let mut text = self.src.map_or_else(|| "?".to_owned(), |v| v.to_string());
        if let Some(alias) = self.alias() {
            text.push_str(&format!(" ({alias})"));
        }
        if let Some(dst) = self.dst {
            text.push_str(" -> ");
            text.push_str(&target(dst, self.group));
        }
        for (word, set) in [("emergency", self.emergency), ("encrypted", self.encrypted)] {
            if set {
                text.push_str(", ");
                text.push_str(word);
            }
        }
        text
    }

    /// The index of this call's slot.
    fn lane(&self) -> usize {
        lane(self.slot)
    }

    fn muted(&self, mute_encrypted: bool) -> bool {
        mute_encrypted && self.encrypted
    }
}

/// The manufacturer of a DMR feature set.
fn vendor(fid: u8) -> Option<&'static str> {
    match fid {
        0x06 | 0x10 => Some("Motorola"),
        0x08 | 0x68 => Some("Hytera"),
        0x0A => Some("Kirisun"),
        0x58 => Some("Tait"),
        0x77 => Some("Vertex Standard"),
        _ => None,
    }
}

fn lane(slot: Option<u8>) -> usize {
    usize::from(slot == Some(2))
}

/// Characters received later fill the blanks of those received before.
fn merge_alias(old: Option<&str>, new: &str) -> String {
    let old: Vec<char> = old.unwrap_or_default().chars().collect();
    let new: Vec<char> = new.chars().collect();
    (0..old.len().max(new.len()).min(64))
        .map(|i| {
            let n = new.get(i).copied().unwrap_or(' ');
            if n == ' ' {
                old.get(i).copied().unwrap_or(' ')
            } else {
                n
            }
        })
        .collect()
}

pub struct Tracker {
    mute_encrypted: bool,
    /// The protocol the instance is set to; `None` = follow what the decoder reports.
    fixed: Option<Protocol>,
    /// What the last sync line said.
    sync: Option<Sync>,
    /// When voice was last seen on the air (a voice sync line).
    voice_seen: Option<u64>,
    /// The last sync line was of a protocol the instance is not set to: call lines that do not
    /// name their protocol belong to it.
    foreign: bool,
    /// The last sync line was a terminator: the link control that follows it belongs to the
    /// call that just ended and must not start it again.
    terminated: bool,
    active: Vec<Call>,
    calls: u64,
    last: Option<Value>,
    /// When the last call of a slot ended and whether its audio was withheld.
    ended: [Option<(u64, bool)>; 2],
    dirty: bool,
    /// When the terminator of each slot was seen; its calls end [`EOS_GRACE_MS`] later.
    ending: [Option<u64>; 2],
    /// Counters and times changed: the status document is due at leisure.
    stale: bool,
    air: [Air; 2],
    repeater: Option<bool>,
    cc: Confirmed,
    ran: Confirmed,
    timeline: Timeline,
    survey: Survey,
    /// Wall clock minus monotonic clock, from the last line.
    wall: u64,
}

impl Tracker {
    #[must_use]
    pub fn new(mute_encrypted: bool, fixed: Option<Protocol>) -> Self {
        Self {
            mute_encrypted,
            fixed,
            sync: None,
            voice_seen: None,
            foreign: false,
            terminated: false,
            active: Vec::new(),
            calls: 0,
            last: None,
            ended: [None; 2],
            dirty: false,
            ending: [None; 2],
            stale: false,
            air: [Air::default(); 2],
            repeater: None,
            cc: Confirmed::default(),
            ran: Confirmed::default(),
            timeline: Timeline::default(),
            survey: Survey::default(),
            wall: 0,
        }
    }

    /// The receiver was moved to another carrier: everything known was about the old one.
    pub fn retune(&mut self, now: u64) -> Vec<Emit> {
        let mut out = Vec::new();
        while !self.active.is_empty() {
            out.extend(self.end_at(0, "lost", now));
        }
        *self = Self {
            dirty: true,
            wall: self.wall,
            ..Self::new(self.mute_encrypted, self.fixed)
        };
        out
    }

    /// Feed one parsed line. `now` is monotonic ms, `unix_ms` the wall clock.
    pub fn line(&mut self, line: Line, now: u64, unix_ms: u64) -> Vec<Emit> {
        self.wall = unix_ms.saturating_sub(now);
        let at = Stamp { now, unix_ms };
        let mut out = self.settle(now);
        // Lines that complete a position leave it pending; anything else publishes it.
        if !matches!(line, Line::Detail(_) | Line::Error) {
            out.extend(self.survey.flush(self.mode(), now, true));
        }
        out.extend(match line {
            Line::Sync(sync) => self.sync(sync, at),
            Line::Call(info) => self.call_info(info, at),
            Line::End { slot } => self.terminator(slot, now),
            _ if self.foreign => Vec::new(),
            other => self.signalling(other, at),
        });
        out
    }

    /// The protocol events are attributed to.
    fn mode(&self) -> &'static str {
        self.sync
            .map(|s| s.protocol)
            .or(self.fixed)
            .unwrap_or(Protocol::Dmr)
            .name()
    }

    /// The slot of the burst on the air, for lines that do not name one.
    fn current_lane(&self) -> usize {
        self.sync.map_or(0, |s| lane(s.slot))
    }

    fn call_on(&self, lane: usize) -> Option<usize> {
        self.active.iter().position(|c| c.lane() == lane)
    }

    fn signalling(&mut self, line: Line, at: Stamp) -> Vec<Emit> {
        let (mode, lane_now) = (self.mode(), self.current_lane());
        match line {
            Line::Alias { slot, text } => {
                let lane = slot.map_or(lane_now, |s| lane(Some(s)));
                if let Some(i) = self.call_on(lane) {
                    let call = &mut self.active[i];
                    let before = call.alias.take();
                    call.alias = Some(merge_alias(before.as_deref(), &text));
                    self.dirty |= call.alias != before;
                    if let (Some(src), Some(alias)) = (call.src, call.alias()) {
                        self.survey.alias(src, alias, at);
                    }
                }
                Vec::new()
            }
            Line::Position(position) => {
                let talker = self.call_on(lane_now).and_then(|i| self.active[i].src);
                // A position inside link control is the talker's; one in a data transfer is
                // the sender's.
                let id = (position.source == "embedded").then_some(talker).flatten();
                self.survey.position(position, lane_now, id, at);
                self.dirty = true;
                Vec::new()
            }
            Line::Detail(detail) => {
                self.survey.detail(detail);
                Vec::new()
            }
            Line::Text(text) => {
                self.dirty = true;
                self.survey.message(lane_now, mode, &text, at)
            }
            Line::Address { source, id } => {
                self.survey.address(lane_now, source, id, at);
                Vec::new()
            }
            Line::DataEncrypted => {
                self.survey.data_encrypted(lane_now, at);
                Vec::new()
            }
            Line::Data(header) => {
                let lane = header.slot.map_or(lane_now, |s| lane(Some(s)));
                let mut out = self.survey.data(lane, mode, &header, at);
                if let Some(text) = &header.text {
                    out.extend(self.survey.message(lane, mode, text, at));
                }
                self.dirty |= !out.is_empty();
                self.segment(lane, "data", at);
                out
            }
            Line::Preamble {
                data,
                group,
                src,
                dst,
            } => {
                let what = if data { "data" } else { "signalling" };
                self.survey
                    .heard(Some(src), Some(dst), Some(group), what, false, at);
                self.stale = true;
                Vec::new()
            }
            Line::GrantKind { group, data } => {
                self.survey.grant_kind(group, data, at);
                Vec::new()
            }
            Line::Grant(grant) => {
                let out = self.survey.grant(lane_now, mode, grant, at);
                self.dirty |= !out.is_empty();
                self.stale = true;
                out
            }
            Line::Site(site) => {
                let (out, changed) = self.survey.site(mode, site, at);
                self.dirty |= changed;
                out
            }
            Line::Neighbours(list) => {
                self.dirty |= self.survey.neighbours(list, at);
                Vec::new()
            }
            Line::Lsns(list) => {
                self.dirty |= self.survey.lsns(list, at);
                Vec::new()
            }
            Line::Error => {
                self.air[lane_now].errors += 1;
                if let Some(i) = self.call_on(lane_now) {
                    self.active[i].errors += 1;
                }
                self.stale = true;
                Vec::new()
            }
            Line::VoiceError(bits) => {
                let bits = u64::from(bits);
                self.air[lane_now].voice_errors += bits;
                if let Some(i) = self.call_on(lane_now) {
                    self.active[i].voice_errors += bits;
                }
                self.stale = true;
                Vec::new()
            }
            Line::Sync(_) | Line::Call(_) | Line::End { .. } => Vec::new(),
        }
    }

    /// The timeline: slot `lane` carries `usage` now.
    fn segment(&mut self, lane: usize, usage: &'static str, at: Stamp) {
        let call = match usage {
            "traffic" => self.call_on(lane).map(|i| {
                let c = &self.active[i];
                InCall {
                    call: c.id.clone(),
                    dst: c.dst,
                    talker: c.src,
                    encrypted: c.encrypted,
                }
            }),
            "data" => self.survey.transfer(lane, at.now).map(|t| InCall {
                call: format!("{}-d{}", t.since_unix_ms, lane + 1),
                dst: t.dst,
                talker: t.src,
                encrypted: t.encrypted,
            }),
            _ => None,
        };
        let content = Content {
            slot: lane as u8 + 1,
            channel: None,
            usage,
            call,
        };
        self.dirty |= self.timeline.set(lane, content, at.unix_ms, at.unix_ms);
    }

    fn sync(&mut self, sync: Sync, at: Stamp) -> Vec<Emit> {
        // A protocol the instance is not set to is not followed.
        self.foreign = self.fixed.is_some_and(|p| p != sync.protocol);
        self.terminated = false;
        if self.foreign {
            return Vec::new();
        }
        // A broken burst without a slot says nothing about either of them.
        if sync.error && sync.slot.is_none() && self.repeater == Some(true) {
            self.air[self.current_lane()].errors += 1;
            self.stale = true;
            return Vec::new();
        }
        self.sync = Some(sync);
        if sync.repeater.is_some() && self.repeater != sync.repeater {
            self.repeater = sync.repeater;
            self.dirty = true;
        }
        let lane = lane(sync.slot);
        if sync.error {
            self.air[lane].errors += 1;
            self.stale = true;
        } else {
            let mut news = self.cc.read(sync.cc);
            news |= self.ran.read(sync.ran);
            if news {
                self.dirty = true;
                for call in &mut self.active {
                    call.cc = call.cc.or(self.cc.value);
                    call.ran = call.ran.or(self.ran.value);
                }
            }
        }
        let usage = match sync.burst {
            Burst::Voice => Some("traffic"),
            Burst::Terminator | Burst::Idle => Some("idle"),
            Burst::Control => Some("control"),
            Burst::Data => Some("data"),
            Burst::Header | Burst::Other => None,
        };
        if let Some(usage) = usage {
            let air = &mut self.air[lane];
            self.dirty |= air.usage != Some(usage) && matches!(usage, "traffic" | "control");
            air.usage = Some(usage);
            air.seen = Some((at.now, at.unix_ms));
            if usage == "traffic" {
                air.voice_at = Some(at.now);
                air.voice_since.get_or_insert(at.now);
            } else {
                air.voice_at = None;
                air.voice_since = None;
            }
        }
        if sync.terminator {
            self.terminated = true;
            return self.terminator(sync.slot, at.now);
        }
        match usage {
            Some("traffic") => {
                self.voice_seen = Some(at.now);
                for call in &mut self.active {
                    // A repeater carries two calls; a burst speaks for its own slot only.
                    if sync.slot.is_none() || call.slot.is_none() || call.slot == sync.slot {
                        call.last_activity = at.now;
                    }
                }
                let anonymous = self.air[lane]
                    .voice_since
                    .is_some_and(|since| at.now.saturating_sub(since) >= ANONYMOUS_MS);
                if self.call_on(lane).is_some() || anonymous {
                    self.segment(lane, "traffic", at);
                }
            }
            Some(usage @ ("control" | "data")) => self.segment(lane, usage, at),
            _ => {}
        }
        Vec::new()
    }

    fn call_info(&mut self, info: CallInfo, at_time: Stamp) -> Vec<Emit> {
        let Stamp { now, unix_ms } = at_time;
        if info.rest_lsn.is_some() && !self.foreign {
            let site = super::lines::Site {
                system: "capacity-plus",
                rest_lsn: info.rest_lsn,
                ..super::lines::Site::default()
            };
            let (_, changed) = self.survey.site(self.mode(), site, at_time);
            self.dirty |= changed;
        }
        if (info.protocol.is_none() && self.foreign) || self.terminated {
            return Vec::new();
        }
        let protocol = info
            .protocol
            .or(self.sync.map(|s| s.protocol))
            .or(self.fixed);
        if self
            .fixed
            .is_some_and(|fixed| protocol.is_some_and(|p| p != fixed))
        {
            return Vec::new();
        }
        // Another call on a slot whose terminator was just seen: the old one is over.
        let mut out = if info.src.is_some() || info.dst.is_some() {
            self.finish(lane(info.slot))
        } else {
            Vec::new()
        };
        let at = self.active.iter().position(|c| c.slot == info.slot);
        // A line without a slot but with encryption news belongs to the only call going on.
        let at = match at {
            None if info.slot.is_none() && info.src.is_none() && info.dst.is_none() => {
                (self.active.len() == 1).then_some(0)
            }
            other => other,
        };
        if let Some(i) = at {
            let call = &self.active[i];
            let differs =
                |old: Option<u32>, new: Option<u32>| old.is_some() && new.is_some() && old != new;
            if differs(call.src, info.src) || differs(call.dst, info.dst) {
                out.extend(self.end_at(i, "new-call", now));
            } else {
                self.active[i].last_activity = now;
                self.refine(i, &info);
                self.heard_call(i, at_time);
                return out;
            }
        }
        // Something to identify the call by is required to start one.
        if info.src.is_none() && info.dst.is_none() {
            return out;
        }
        self.calls += 1;
        let (cc, ran) = (self.cc.value, self.ran.value);
        let call = Call {
            id: match info.slot {
                Some(slot) => format!("{unix_ms}-s{slot}"),
                None => unix_ms.to_string(),
            },
            mode: protocol,
            slot: info.slot,
            src: info.src,
            dst: info.dst,
            group: info.group,
            cc: info.cc.or(cc),
            ran: info.ran.or(ran),
            key_id: info.key_id,
            emergency: info.emergency,
            broadcast: info.broadcast,
            ovcm: info.ovcm,
            priority: info.priority,
            fid: info.fid.filter(|f| *f != 0),
            alias: None,
            errors: 0,
            voice_errors: 0,
            encrypted: info.encrypted == Some(true),
            algorithm: info.algorithm,
            started_unix_ms: unix_ms,
            started: now,
            last_activity: now,
            voice_samples: 0,
            muted_samples: 0,
        };
        let mut data = call.describe();
        data.insert("summary".into(), json!(call.summary()));
        out.push(Emit {
            kind: "dsd.call.start",
            data: Value::Object(data),
        });
        self.active.push(call);
        let i = self.active.len() - 1;
        self.heard_call(i, at_time);
        let c = &self.active[i];
        self.survey.count_call(c.src, c.dst);
        out
    }

    /// Who the call of index `i` is between goes to the list of radios and the timeline.
    fn heard_call(&mut self, i: usize, at: Stamp) {
        let c = &self.active[i];
        let (src, dst, group, encrypted, lane) = (c.src, c.dst, c.group, c.encrypted, c.lane());
        self.survey.heard(src, dst, group, "voice", encrypted, at);
        self.segment(lane, "traffic", at);
    }

    /// Later lines of the same call fill in what the first one lacked.
    fn refine(&mut self, i: usize, info: &CallInfo) {
        let (cc, ran) = (self.cc.value, self.ran.value);
        let call = &mut self.active[i];
        let before = call.describe();
        call.key_id = info.key_id.or(call.key_id);
        call.emergency |= info.emergency;
        call.broadcast |= info.broadcast;
        call.ovcm |= info.ovcm;
        call.priority = info.priority.or(call.priority);
        call.fid = info.fid.filter(|f| *f != 0).or(call.fid);
        call.src = call.src.or(info.src);
        call.dst = call.dst.or(info.dst);
        call.group = call.group.or(info.group);
        call.cc = call.cc.or(info.cc).or(cc);
        call.ran = call.ran.or(info.ran).or(ran);
        if info.encrypted == Some(true) {
            call.encrypted = true;
        }
        if info.algorithm.is_some() {
            call.algorithm.clone_from(&info.algorithm);
        }
        if call.describe() != before {
            self.dirty = true;
        }
    }

    /// A transmission ended. The voice of its last frame may still be on its way on the tool's
    /// other pipe, so the call is closed a moment later ([`Self::settle`]).
    fn terminator(&mut self, slot: Option<u8>, now: u64) -> Vec<Emit> {
        let lanes: &[usize] = match slot {
            Some(2) => &[1],
            Some(_) => &[0],
            None => &[0, 1],
        };
        for &lane in lanes {
            self.air[lane].voice_at = None;
            self.air[lane].voice_since = None;
            if self.call_on(lane).is_some() {
                self.ending[lane].get_or_insert(now);
            } else {
                self.dirty |= self.timeline.close(lane, self.wall + now);
            }
        }
        Vec::new()
    }

    /// End the calls of `lane` whose terminator was seen.
    fn finish(&mut self, lane: usize) -> Vec<Emit> {
        let mut out = Vec::new();
        if let Some(seen) = self.ending[lane].take() {
            while let Some(i) = self.call_on(lane) {
                out.extend(self.end_at(i, "eos", seen));
            }
            self.dirty |= self.timeline.close(lane, self.wall + seen);
        }
        out
    }

    fn settle(&mut self, now: u64) -> Vec<Emit> {
        let mut out = Vec::new();
        for lane in 0..2 {
            if self.ending[lane].is_some_and(|at| now.saturating_sub(at) >= EOS_GRACE_MS) {
                out.extend(self.finish(lane));
            }
        }
        out
    }

    /// The slots (0 and 1) whose voice the decoder is putting out, the one talking longest
    /// first. With no sync line to tell
    /// (a log that is behind), those with a call, else the first.
    #[must_use]
    pub fn voiced(&self, now: u64) -> Vec<usize> {
        let mut fresh: Vec<usize> = (0..2)
            .filter(|i| {
                self.air[*i]
                    .voice_at
                    .is_some_and(|at| now.saturating_sub(at) < VOICE_FRESH_MS)
            })
            .collect();
        if !fresh.is_empty() {
            fresh.sort_by_key(|i| self.air[*i].voice_since);
            return fresh;
        }
        let mut calls: Vec<usize> = self.active.iter().map(Call::lane).collect();
        calls.sort_unstable();
        calls.dedup();
        if calls.is_empty() { vec![0] } else { calls }
    }

    /// The call of slot `lane` as the selection sees it. Voice without link control is a call of
    /// nobody known.
    #[must_use]
    pub fn candidate(&self, lane: usize, now: u64) -> Candidate {
        match self.call_on(lane) {
            Some(i) => self.candidate_of(&self.active[i]),
            None => Candidate {
                call: anonymous(lane),
                slots: vec![lane as u8 + 1],
                // The tail of a call that just ended keeps that call's fate.
                withheld: self.ended[lane]
                    .is_some_and(|(at, muted)| muted && now.saturating_sub(at) <= TAIL_MS),
                ..Candidate::default()
            },
        }
    }

    fn candidate_of(&self, call: &Call) -> Candidate {
        Candidate {
            call: call.id.clone(),
            dst: call.dst,
            src: call.src,
            talker: None,
            priority: if call.emergency {
                15
            } else {
                call.priority.unwrap_or(0)
            },
            slots: vec![call.lane() as u8 + 1],
            withheld: call.muted(self.mute_encrypted),
        }
    }

    /// The calls on the air as the selection sees them.
    #[must_use]
    pub fn candidates(&self) -> Vec<Candidate> {
        self.active.iter().map(|c| self.candidate_of(c)).collect()
    }

    /// `samples` of decoded voice (8 kHz) of slot `lane` arrived.
    pub fn decoded(&mut self, lane: usize, samples: u64, now: u64) {
        let mute = self.mute_encrypted;
        for call in self.active.iter_mut().filter(|c| c.lane() == lane) {
            call.last_activity = now;
            if call.muted(mute) {
                call.muted_samples += samples;
            } else {
                call.voice_samples += samples;
            }
        }
    }

    /// Time passes; ends calls and segments that went silent.
    pub fn tick(&mut self, now: u64) -> Vec<Emit> {
        let mut out = self.settle(now);
        out.extend(self.survey.flush(self.mode(), now, false));
        while let Some(i) = self
            .active
            .iter()
            .position(|c| now.saturating_sub(c.last_activity) >= IDLE_END_MS)
        {
            out.extend(self.end_at(i, "lost", now));
        }
        for lane in 0..2 {
            let quiet = self.air[lane]
                .seen
                .is_none_or(|(at, _)| now.saturating_sub(at) >= SEGMENT_GAP_MS);
            if quiet && self.call_on(lane).is_none() {
                self.dirty |= self.timeline.lose(lane);
            }
        }
        let unix = self.wall + now;
        self.timeline.advance(unix);
        self.timeline.prune(unix);
        self.dirty |= self.survey.expire(now);
        out
    }

    /// The adapter is going away.
    pub fn shutdown(&mut self, now: u64) -> Vec<Emit> {
        let mut out = self.finish(0);
        out.extend(self.finish(1));
        while !self.active.is_empty() {
            out.extend(self.end_at(0, "stop", now));
        }
        out
    }

    fn end_at(&mut self, i: usize, reason: &'static str, now: u64) -> Vec<Emit> {
        let call = self.active.remove(i);
        let until = if reason == "lost" {
            call.last_activity
        } else {
            now
        };
        self.ended[call.lane()] = Some((now, call.muted(self.mute_encrypted)));
        self.dirty |= self.timeline.close(call.lane(), self.wall + until);
        let mut data = call.describe();
        data.insert("summary".into(), json!(call.summary()));
        data.insert("errors".into(), json!(call.errors));
        data.insert("voice_errors".into(), json!(call.voice_errors));
        data.insert(
            "duration_ms".into(),
            json!(until.saturating_sub(call.started)),
        );
        data.insert(
            "audio_ms".into(),
            json!(call.voice_samples * 1000 / VOICE_RATE),
        );
        if call.muted_samples > 0 {
            data.insert("muted".into(), json!(true));
        }
        data.insert("reason".into(), json!(reason));
        let data = Value::Object(data);
        self.last = Some(data.clone());
        vec![Emit {
            kind: "dsd.call.end",
            data,
        }]
    }

    /// Whether the status document changed without an event (late encryption news).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Whether only counters and times changed since the last call of this.
    pub fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    /// The tool part of the status document is added by the caller, `audio` by the selection.
    #[must_use]
    pub fn status(&self, tool: &Value) -> Value {
        let now: Vec<Value> = self
            .active
            .iter()
            .map(|call| {
                let mut data = call.describe();
                data.insert("started_unix_ms".into(), json!(call.started_unix_ms));
                data.insert("errors".into(), json!(call.errors));
                data.insert("voice_errors".into(), json!(call.voice_errors));
                if let Some(position) = call.src.and_then(|id| self.survey.position_of(id)) {
                    data.insert("position".into(), position.clone());
                }
                // The alias of an earlier call of this radio, until this one brings it.
                if call.alias().is_none()
                    && let Some(alias) = call.src.and_then(|id| self.survey.alias_of(id))
                {
                    data.insert("alias".into(), json!(alias));
                }
                if call.muted(self.mute_encrypted) {
                    data.insert("muted".into(), json!(true));
                }
                Value::Object(data)
            })
            .collect();
        let mut status =
            json!({ "tool": tool, "now": now, "last": self.last, "calls": self.calls });
        let mut signal = Map::new();
        if let Some(repeater) = self.repeater {
            let mode = if repeater { "repeater" } else { "simplex" };
            signal.insert("mode".into(), json!(mode));
        }
        if let Some(cc) = self.cc.value {
            signal.insert("cc".into(), json!(cc));
        }
        if let Some(ran) = self.ran.value {
            signal.insert("ran".into(), json!(ran));
        }
        status["signal"] = Value::Object(signal);
        status["slots"] = self
            .air
            .iter()
            .zip(1..)
            .filter_map(|(air, slot)| {
                let (_, unix_ms) = air.seen?;
                Some(json!({
                    "slot": slot,
                    "use": air.usage,
                    "last_seen_unix_ms": unix_ms,
                    "errors": air.errors,
                    "voice_errors": air.voice_errors,
                }))
            })
            .collect::<Vec<_>>()
            .into();
        status["timeline"] = self.timeline.describe().into();
        self.survey.describe(&mut status);
        status
    }
}

/// The id of a slot's voice while no link control names its call.
#[must_use]
pub fn anonymous(lane: usize) -> String {
    format!("slot{}", lane + 1)
}

#[cfg(test)]
mod tests {
    use super::super::lines::parse_line;
    use super::*;

    /// A block of voice of every slot the tracker says is talking; true when one may be played.
    fn play(t: &mut Tracker, samples: u64, now: u64) -> bool {
        let mut any = false;
        for lane in t.voiced(now) {
            any |= !t.candidate(lane, now).withheld;
            t.decoded(lane, samples, now);
        }
        any
    }

    fn feed(t: &mut Tracker, text: &str, now: u64) -> Vec<Emit> {
        let line = parse_line(text).unwrap_or_else(|| panic!("{text:?} is not a line"));
        t.line(line, now, 1_700_000_000_000 + now)
    }

    /// A terminator and the moment after it, at which the call is closed.
    fn terminate(t: &mut Tracker, line: &str, now: u64) -> Vec<Emit> {
        assert!(feed(t, line, now).is_empty());
        t.tick(now + EOS_GRACE_MS)
    }

    const DMR_S1: &str = "Slot 1 TGT=91 SRC=3101234 FLCO=0x00 FID=0x00 SVC=0x00 Group Voice";

    #[test]
    fn a_dmr_call_starts_plays_and_ends_with_the_terminator() {
        let mut t = Tracker::new(true, None);
        for now in [870, 880, 890, 900] {
            assert!(feed(&mut t, "Sync: +DMR  BS VOICE | Color Code=02", now).is_empty());
        }
        let out = feed(&mut t, DMR_S1, 1000);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "dsd.call.start");
        let d = &out[0].data;
        assert_eq!(d["mode"], "dmr");
        assert_eq!(
            (d["slot"].as_u64(), d["src"].as_u64(), d["dst"].as_u64()),
            (Some(1), Some(3_101_234), Some(91))
        );
        assert_eq!(
            (
                d["group"].as_bool(),
                d["cc"].as_u64(),
                d["encrypted"].as_bool()
            ),
            (Some(true), Some(2), Some(false))
        );
        assert_eq!(d["call"], "1700000001000-s1");
        // The same link control again is the same call.
        assert!(feed(&mut t, DMR_S1, 1360).is_empty());
        assert!(play(&mut t, 320, 1400));
        assert!(play(&mut t, 320, 1440));
        let out = terminate(&mut t, "Slot 1 TLC", 1500);
        assert_eq!(out[0].kind, "dsd.call.end");
        assert_eq!(out[0].data["reason"], "eos");
        assert_eq!(out[0].data["duration_ms"], 500);
        assert_eq!(out[0].data["audio_ms"], 80);
        assert_eq!(t.status(&Value::Null)["last"]["src"], 3_101_234);
        assert_eq!(t.status(&Value::Null)["calls"], 1);
        assert_eq!(t.status(&Value::Null)["now"], json!([]));
    }

    #[test]
    fn the_two_dmr_slots_are_independent_calls() {
        let mut t = Tracker::new(true, Some(Protocol::Dmr));
        feed(&mut t, DMR_S1, 1000);
        feed(&mut t, "Slot 2 TGT=9 SRC=77 FLCO=0x00 SVC=0x00 Group", 1010);
        assert_eq!(
            t.status(&Value::Null)["now"].as_array().map(Vec::len),
            Some(2)
        );
        let out = terminate(&mut t, "Slot 2 TLC", 1200);
        assert_eq!(out[0].data["src"], 77);
        assert_eq!(
            t.status(&Value::Null)["now"].as_array().map(Vec::len),
            Some(1)
        );
        // Another talker on slot 1 replaces the first.
        let out = feed(&mut t, "Slot 1 TGT=91 SRC=555 FLCO=0x00 Group", 1300);
        assert_eq!(out[0].kind, "dsd.call.end");
        assert_eq!(out[0].data["reason"], "new-call");
        assert_eq!(out[1].kind, "dsd.call.start");
        assert_eq!(out[1].data["src"], 555);
    }

    #[test]
    fn encryption_news_after_the_start_marks_the_call_and_mutes_it() {
        let mut t = Tracker::new(true, None);
        feed(&mut t, DMR_S1, 1000);
        assert!(play(&mut t, 320, 1020));
        assert!(feed(&mut t, "Slot 1 PI Header ALG ID: 0x21 KEY ID: 0x01", 1100).is_empty());
        assert!(t.take_dirty());
        assert!(!t.take_dirty());
        assert!(!play(&mut t, 320, 1120));
        assert_eq!(t.status(&Value::Null)["now"][0]["muted"], true);
        let out = terminate(&mut t, "Slot 1 TLC", 1200);
        assert_eq!(out[0].data["encrypted"], true);
        assert_eq!(out[0].data["algorithm"], "0x21");
        assert_eq!(out[0].data["muted"], true);
        // The tail of the withheld call stays withheld.
        assert!(!play(&mut t, 320, 1300));
        assert!(play(&mut t, 320, 2000));
    }

    #[test]
    fn encrypted_audio_plays_when_muting_is_off() {
        let mut t = Tracker::new(false, None);
        feed(&mut t, "Slot 1 TGT=9 SRC=5 FLCO=0x00 SVC=0x40 Group", 1000);
        assert!(play(&mut t, 320, 1020));
        let out = t.tick(10_000);
        assert_eq!(out[0].data["encrypted"], true);
        assert!(out[0].data.get("muted").is_none());
    }

    #[test]
    fn a_vanished_transmitter_ends_by_timeout_at_its_last_sign_of_life() {
        let mut t = Tracker::new(true, None);
        feed(&mut t, "NXDN VCALL Source: 10 Target: 20 RAN: 4", 1000);
        assert!(play(&mut t, 320, 1500));
        assert!(t.tick(2000).is_empty());
        let out = t.tick(1500 + IDLE_END_MS);
        assert_eq!(out[0].data["reason"], "lost");
        assert_eq!(out[0].data["duration_ms"], 500);
        assert_eq!(out[0].data["mode"], "nxdn");
        assert_eq!(out[0].data["ran"], 4);
        assert!(out[0].data.get("slot").is_none());
    }

    #[test]
    fn a_protocol_the_instance_is_not_set_to_is_ignored() {
        let mut t = Tracker::new(true, Some(Protocol::Nxdn));
        assert!(feed(&mut t, "Sync: +DMR  BS VOICE | Color Code=02", 900).is_empty());
        assert!(feed(&mut t, DMR_S1, 1000).is_empty());
        assert_eq!(t.status(&Value::Null)["calls"], 0);
    }

    #[test]
    fn audio_without_a_call_plays_and_shutdown_closes_open_calls() {
        let mut t = Tracker::new(true, None);
        assert!(play(&mut t, 320, 10));
        feed(&mut t, DMR_S1, 1000);
        let out = t.shutdown(1100);
        assert_eq!(out[0].data["reason"], "stop");
        assert!(t.shutdown(1200).is_empty());
    }
    #[test]
    fn one_bad_burst_does_not_change_the_colour_code() {
        let mut t = Tracker::new(true, None);
        let line = |cc: u8, slot: u8| {
            format!("Sync: +DMR  [SLOT{slot}]  slot2  | Color Code={cc:02} | VC1")
        };
        for now in 0..4 {
            feed(&mut t, &line(1, 1), 100 + now * 30);
        }
        // Three lines in a row carry what one burst was decoded as.
        for now in 0..3 {
            feed(&mut t, &line(2, 1), 300 + now * 30);
        }
        let out = feed(&mut t, DMR_S1, 500);
        assert_eq!(out[0].data["cc"], 1);
        assert_eq!(t.status(&Value::Null)["signal"]["cc"], 1);
    }

    #[test]
    fn a_retune_forgets_the_old_channel() {
        let mut t = Tracker::new(true, None);
        for now in 0..5 {
            feed(
                &mut t,
                "Sync: +DMR  [SLOT1]  slot2  | Color Code=03 | VC1",
                now * 30,
            );
        }
        feed(&mut t, DMR_S1, 200);
        feed(
            &mut t,
            "C_ALOHA_SYS_PARMS: Tiny; Net ID: 3; Site ID: 1.1; SYS: 0010;",
            210,
        );
        let out = t.retune(300);
        assert_eq!(out[0].data["reason"], "lost");
        let status = t.status(&Value::Null);
        assert_eq!(status["timeline"], json!([]));
        assert_eq!(status["ids"], json!([]));
        assert_eq!(status["signal"], json!({}));
        assert_eq!(
            (&status["calls"], &status["last"]),
            (&json!(0), &Value::Null)
        );
        assert!(status.get("site").is_none());
    }

    #[test]
    fn the_timeline_and_the_radios_follow_the_calls_of_both_slots() {
        let mut t = Tracker::new(true, None);
        feed(&mut t, DMR_S1, 1000);
        feed(&mut t, "Slot 2 TGT=9 SRC=77 FLCO=0x00 SVC=0x40 Group", 1100);
        feed(
            &mut t,
            " Slot 0 - Talker Alias Block Num: 1; Valid Block; Talker Alias: N0CALL  ",
            1150,
        );
        terminate(&mut t, "Slot 1 TLC", 1500);
        let status = t.status(&Value::Null);
        let timeline = status["timeline"].as_array().expect("timeline");
        assert_eq!(timeline.len(), 2);
        assert_eq!(timeline[0]["slot"], 1);
        assert_eq!(timeline[0]["talker"], 3_101_234);
        assert!(timeline[0]["to_unix_ms"].is_u64());
        assert_eq!(timeline[1]["encrypted"], true);
        let ids = status["ids"].as_array().expect("ids");
        let radio = ids.iter().find(|e| e["id"] == 3_101_234).expect("radio");
        assert_eq!(radio["alias"], "N0CALL");
        assert_eq!(
            (&radio["calls"], &radio["partner"]),
            (&json!(1), &json!(91))
        );
    }
    #[test]
    fn repeated_terminators_end_a_call_once_and_the_next_one_does_not_wait() {
        let mut t = Tracker::new(true, None);
        feed(&mut t, DMR_S1, 1000);
        for now in [1500, 1560] {
            assert!(feed(&mut t, "Slot 1 TLC", now).is_empty());
        }
        // Terminators of a slot with no call mean nothing.
        assert!(feed(&mut t, "Slot 2 TLC", 1570).is_empty());
        let out = feed(&mut t, "Slot 1 TLC", 1620);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data["duration_ms"], 500);
        assert!(t.tick(2000).is_empty());
        // Link control of the next call within the grace time closes the old one first.
        feed(&mut t, DMR_S1, 3000);
        feed(&mut t, "Slot 1 TLC", 3100);
        let out = feed(&mut t, "Slot 1 TGT=7 SRC=3101234 FLCO=0x03", 3110);
        let kinds: Vec<_> = out.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, ["dsd.call.end", "dsd.call.start"]);
    }
}
