//! Direct mode (DMO, EN 300 396) receive: burst detection, lower MAC, PDUs and call state,
//! everything `tetra-rx` does for TMO. IQ goes in; events and speech traffic slots (in the
//! format the ETSI channel decoder takes) come out. No I/O. `docs/tetra-dmo-notes.md` has the
//! constants and field layouts with their clause numbers.

pub mod burst;
pub mod call;
pub mod coding;
pub mod pdu;
pub mod sds;

use serde_json::{Value, json};

use crate::tetra::call::{Emit, SYNC_LOST_MS};
use crate::tetra::phy::SAMPLE_RATE;
use crate::tetra::voice::Candidate;
use burst::{Burst, FRAME, Kind};
use call::{Context, TIMING_TOLERANCE, Timing, Tracker};
use pdu::{Encryption, Normal, Sch, Signalling};

/// Bit ranges of the burst blocks (tables 15 and 16), zero based.
pub const SYNC_BLOCK_1: (usize, usize) = (94, 214);
pub const SYNC_BLOCK_2: (usize, usize) = (252, 468);
pub const NORMAL_BLOCK_1: (usize, usize) = (14, 230);
pub const NORMAL_BLOCK_2: (usize, usize) = (252, 468);

/// What a chunk of samples produced.
#[derive(Debug, Default)]
pub struct Output {
    pub emits: Vec<Emit>,
    /// A direct mode synchronisation burst was decoded.
    pub synced: bool,
    /// The first one after a pause.
    pub first_sync: bool,
}

/// A fragmented message being collected (clause 8.5.4).
struct Fragments {
    header: Signalling,
    context: Context,
    timing: Timing,
    colour: u32,
    remaining: u8,
    /// Position of the synchronisation burst or last fragment.
    /// Frames from `timing` to the one whose slot 1 brings the next fragment.
    frames: u32,
}

/// The next frame after `frames` from frame `fnr` that may carry a fragment (not frame 18).
fn next_frame(fnr: u8, frames: u32) -> u32 {
    let next = frames + 1;
    next + u32::from((u32::from(fnr) - 1 + next) % 18 == 17)
}

/// Everything above the bursts. The samples go through a [`Scanner`] first, which the caller
/// owns, so that this state is only locked while a burst is handled.
pub struct Receiver {
    pub tracker: Tracker,
    fragments: Option<Fragments>,
    /// Carrier offset of the last synchronisation burst, Hz.
    offset_hz: f32,
    /// Time of the last synchronisation burst, ms.
    last_sync: Option<u64>,
    /// Channel, timeslot, frame and level of that burst.
    last_burst: Option<BurstPlace>,
}

#[derive(Clone, Copy)]
struct BurstPlace {
    channel_b: bool,
    tn: u8,
    fnr: u8,
    level: f32,
}

impl Receiver {
    #[must_use]
    pub fn new(mute_encrypted: bool) -> Self {
        Self {
            tracker: Tracker::new(mute_encrypted),
            fragments: None,
            offset_hz: 0.0,
            last_sync: None,
            last_burst: None,
        }
    }

    #[must_use]
    pub fn offset_hz(&self) -> f32 {
        self.offset_hz
    }

    /// Whether a synchronisation burst was decoded in the last `ms` milliseconds.
    #[must_use]
    pub fn synced_within(&self, ms: u64, now: u64) -> bool {
        self.last_sync.is_some_and(|at| now.saturating_sub(at) < ms)
    }

    /// Add what direct mode knows to the status document.
    pub fn describe(&self, status: &mut Value, now: u64) {
        if self.synced_within(SYNC_LOST_MS, now) {
            let mut signal = json!({
                "sync": true,
                "mode": "dmo",
                "offset_hz": self.offset_hz.round() as i32,
            });
            if let Some(place) = self.last_burst {
                signal["channel"] = json!(call::channel_name(place.channel_b));
                signal["slot"] = json!(place.tn);
                signal["frame"] = json!(place.fnr);
                if let Some(level) = call::level_dbfs(place.level) {
                    signal["level_dbfs"] = json!(level);
                }
            }
            status["signal"] = signal;
        }
        self.tracker.describe(status);
    }

    /// Handle the bursts a scanner found; `position` is the scanner's sample position, `now`
    /// monotonic ms, `unix_ms` the wall clock. `play` takes each
    /// speech traffic slot, as the channel decoder's input block, with the call it belongs to
    /// (`withheld` when it must not be heard), and says whether the decoder took it.
    pub fn process(
        &mut self,
        bursts: &[Burst],
        position: i64,
        now: u64,
        unix_ms: u64,
        play: &mut dyn FnMut(Candidate, Vec<u8>) -> bool,
    ) -> Output {
        let mut out = Output::default();
        for burst in bursts {
            // Several bursts of one large chunk keep their order and distance in time.
            let age = (position - burst.t0).max(0) as u64;
            let back = age * 1000 / u64::from(SAMPLE_RATE);
            let (now, unix_ms) = (now.saturating_sub(back), unix_ms.saturating_sub(back));
            match burst.kind {
                Kind::Sync => self.sync_burst(burst, now, unix_ms, &mut out),
                Kind::Normal => self.normal_burst(burst, now, unix_ms, play, &mut out),
                Kind::Stolen => self.stolen_burst(burst, now, unix_ms, &mut out),
            }
        }
        out
    }

    fn sync_burst(&mut self, burst: &Burst, now: u64, unix_ms: u64, out: &mut Output) {
        let block = burst.bits(SYNC_BLOCK_1.0, SYNC_BLOCK_1.1);
        let Some(header) =
            coding::decode(coding::SCH_S, block, 0).and_then(|bits| pdu::parse_sch_s(&bits))
        else {
            return;
        };
        out.synced = true;
        out.first_sync |= !self.synced_within(SYNC_LOST_MS, now);
        self.last_sync = Some(now);
        self.offset_hz =
            burst.offset * crate::tetra::phy::SYMBOL_RATE as f32 / std::f32::consts::TAU;
        let block = burst.bits(SYNC_BLOCK_2.0, SYNC_BLOCK_2.1);
        let second = coding::decode(coding::SCH_H, block, 0);
        match header {
            Sch::Presence { comm, state } => {
                let fields = second.and_then(|bits| {
                    let mut r = pdu::Bits::new(&bits);
                    Some((r.take(10)? as u16, r.take(24)?))
                });
                self.tracker
                    .presence(comm, state, fields.map(|f| f.0), fields.map(|f| f.1), now);
            }
            Sch::Sync(info) => {
                self.last_burst = Some(BurstPlace {
                    channel_b: info.channel_b,
                    tn: info.tn,
                    fnr: info.fnr,
                    level: burst.level,
                });
                let Some(signalling) = second.and_then(|bits| pdu::parse_sync_block(&bits, &info))
                else {
                    return;
                };
                let timing = Timing::new(burst.t0, &info);
                let context = Context {
                    channel_b: info.channel_b,
                    comm: info.comm,
                    master_link: info.master_link,
                    timing: Some(timing),
                    level: burst.level,
                };
                if signalling.slots == 0 {
                    out.emits
                        .extend(self.tracker.signalling(&signalling, context, now, unix_ms));
                    return;
                }
                let network = if info.comm == pdu::Comm::Direct {
                    signalling.mni
                } else {
                    signalling.via_address.map(u32::from)
                };
                // Without the colour code (DM-2-C) the rest cannot be read.
                self.fragments = match (network, signalling.source.value()) {
                    (Some(network), Some(source)) => Some(Fragments {
                        colour: coding::colour_code(network, source),
                        remaining: signalling.slots,
                        // The repetitions of the first part end with countdown zero.
                        frames: next_frame(timing.fnr, u32::from(signalling.countdown)),
                        header: signalling,
                        context,
                        timing,
                    }),
                    _ => None,
                };
            }
        }
    }

    fn normal_burst(
        &mut self,
        burst: &Burst,
        now: u64,
        unix_ms: u64,
        play: &mut dyn FnMut(Candidate, Vec<u8>) -> bool,
        out: &mut Output,
    ) {
        let mut bits = burst.bits(NORMAL_BLOCK_1.0, NORMAL_BLOCK_1.1).to_vec();
        bits.extend_from_slice(burst.bits(NORMAL_BLOCK_2.0, NORMAL_BLOCK_2.1));
        if self.fragment(burst, &bits, now, unix_ms, out) {
            return;
        }
        let Some((call, colour, _)) = self.tracker.traffic_slot(burst.t0, burst.level) else {
            return;
        };
        if self.tracker.voice(call, burst.t0, true, now).is_some()
            && let Some(candidate) = self.tracker.candidate(call)
            && play(candidate, coding::speech_block(&bits, colour))
        {
            self.tracker.played(call);
        }
    }

    /// An SCH/F continuation of a fragmented message; true when the burst was one.
    fn fragment(
        &mut self,
        burst: &Burst,
        bits: &[f32],
        now: u64,
        unix_ms: u64,
        out: &mut Output,
    ) -> bool {
        let Some(pending) = self.fragments.as_mut() else {
            return false;
        };
        let expected = pending.timing.slot1 + i64::from(pending.frames) * FRAME;
        if burst.t0 < expected - TIMING_TOLERANCE {
            return false;
        }
        // Every frame's slot 1 but frame 18 must bring the next fragment: one that was missed
        // or does not decode loses the message (clause 8.5.4.2).
        let type1 = (burst.t0 <= expected + TIMING_TOLERANCE)
            .then(|| coding::decode(coding::SCH_F, bits, pending.colour))
            .flatten();
        let Some(type1) = type1 else {
            self.fragments = None;
            return false;
        };
        match pdu::parse_normal(&type1, pending.context.comm) {
            Some(Normal::Fragment { end, data }) => {
                pending.header.body.extend(data);
                pending.remaining = pending.remaining.saturating_sub(1);
                pending.frames = next_frame(pending.timing.fnr, pending.frames);
                if end && let Some(done) = self.fragments.take() {
                    out.emits.extend(self.tracker.signalling(
                        &done.header,
                        done.context,
                        now,
                        unix_ms,
                    ));
                } else if self.fragments.as_ref().is_some_and(|f| f.remaining == 0) {
                    self.fragments = None;
                }
            }
            // A whole message ends the fragmented one (clause 8.5.4.1).
            _ => self.fragments = None,
        }
        true
    }

    /// STCH in one or both half slots (clause 8.6.5.3 of EN 300 396-3).
    fn stolen_burst(&mut self, burst: &Burst, now: u64, unix_ms: u64, out: &mut Output) {
        let Some((call, colour, comm)) = self.tracker.traffic_slot(burst.t0, burst.level) else {
            return;
        };
        let half = |range: (usize, usize)| {
            coding::decode(coding::SCH_H, burst.bits(range.0, range.1), colour)
                .and_then(|bits| pdu::parse_normal(&bits, comm))
        };
        let first = half(NORMAL_BLOCK_1);
        let second_stolen = match &first {
            Some(Normal::Data { second_stolen, .. } | Normal::UserSignal { second_stolen }) => {
                *second_stolen
            }
            _ => true,
        };
        let second = second_stolen.then(|| half(NORMAL_BLOCK_2)).flatten();
        // A second half that is not stolen is speech, but half a slot of speech is coded
        // differently and is not decoded.
        if !second_stolen {
            self.tracker.voice(call, burst.t0, false, now);
        }
        let Some((context, source)) = self.tracker.context_of(call) else {
            return;
        };
        let mut messages = Vec::new();
        if let Some(Normal::Data {
            mut signalling,
            fragmented,
            null: false,
            ..
        }) = first
        {
            if !fragmented {
                messages.push(signalling);
            } else if let Some(Normal::Fragment { end: true, data }) = &second {
                signalling.body.extend_from_slice(data);
                messages.push(signalling);
            }
        }
        if let Some(Normal::Data {
            signalling,
            null: false,
            ..
        }) = second
        {
            messages.push(signalling);
        }
        for mut signalling in messages {
            // A DMAC-DATA PDU may leave the source out (clause 8.5.2.1.2).
            if signalling.source.value().is_none() && signalling.encryption != Encryption::C {
                signalling.source = source;
            }
            if signalling.message.is_some() {
                out.emits
                    .extend(self.tracker.signalling(&signalling, context, now, unix_ms));
            }
        }
    }
}
