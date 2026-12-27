//! What was seen around the serving cell, for the status document only: neighbour cells, the use
//! of the four downlink timeslots, channel allocations, groups and subscribers, the CMCE and MM
//! PDU names, and the burst rate. Pure. Every list is capped and ages out, because the status
//! document is polled (`docs/plugins-tetra.md`, "Status document").

use std::collections::VecDeque;

use serde_json::{Map, Value, json};

use super::tetmon::{Allocation, NeighbourInfo, SlotUse};

/// Neighbour cells kept; one not repeated for [`NEIGHBOUR_MS`] is dropped.
pub const MAX_NEIGHBOURS: usize = 32;
pub const NEIGHBOUR_MS: u64 = 600_000;
/// Channel allocations kept, and for how long.
pub const MAX_CHANNELS: usize = 16;
pub const CHANNEL_MS: u64 = 60_000;
/// Groups and subscribers kept (the longest silent one goes first), and for how long.
pub const MAX_SSIS: usize = 100;
pub const SSI_MS: u64 = 3_600_000;
/// Distinct PDU names counted.
pub const MAX_PDUS: usize = 32;
/// A timeslot reading older than this is no longer shown.
pub const SLOT_MS: u64 = 10_000;
/// The burst rate is averaged over this window.
const BURST_WINDOW_MS: u64 = 5_000;
/// An allocation this recent may belong to a call that is only now being set up (the console and
/// the datagrams of the decoder are read separately).
const ALLOCATION_RACE_MS: u64 = 1_000;
/// Bursts kept for the rate: the window at the nominal 70.6 bursts per second, with margin.
const MAX_BURSTS: usize = 512;

/// A moment on both clocks: monotonic milliseconds for ageing, Unix milliseconds for display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub ms: u64,
    pub unix_ms: u64,
}

impl Stamp {
    fn older_than(self, now: u64, ms: u64) -> bool {
        now.saturating_sub(self.ms) >= ms
    }
}

struct Neighbour {
    info: NeighbourInfo,
    seen: Stamp,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    /// The confirmed use.
    shown: Option<SlotUse>,
    /// The last reading: the access assignment is not error corrected, so a change counts only
    /// when it is read twice in a row.
    last: Option<SlotUse>,
    seen: Stamp,
}

struct Channel {
    allocation: Allocation,
    count: u64,
    seen: Stamp,
}

/// Whether an SSI names a group or one radio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SsiKind {
    #[default]
    Unknown,
    Group,
    Subscriber,
}

#[derive(Default)]
struct Ssi {
    ssi: u32,
    kind: SsiKind,
    calls: u64,
    messages: u64,
    partner: Option<u32>,
    last: Option<String>,
    encrypted: bool,
    seen: Stamp,
}

/// What happened to an SSI.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sighting<'a> {
    pub ssi: u32,
    pub kind: SsiKind,
    /// Count one more call, or one more message.
    pub call: bool,
    pub message: bool,
    pub partner: Option<u32>,
    /// What was heard last: a PDU name or a kind of event.
    pub what: Option<&'a str>,
    pub encrypted: bool,
}

#[derive(Default)]
pub struct Survey {
    neighbours: Vec<Neighbour>,
    slots: [Slot; 4],
    channels: Vec<Channel>,
    ssis: Vec<Ssi>,
    pdus: Vec<(String, u64, Stamp)>,
    bursts: VecDeque<u64>,
    burst_since: Option<u64>,
    burst_rate: Option<u64>,
}

impl Survey {
    /// The receiver moved to another cell: what belongs to a cell goes; groups and subscribers
    /// stay unless the network changed too.
    pub fn new_cell(&mut self, new_network: bool) {
        self.neighbours.clear();
        self.slots = Default::default();
        self.channels.clear();
        self.pdus.clear();
        if new_network {
            self.ssis.clear();
        }
    }

    /// Take over what is known about a neighbour. Returns the merged picture when it is new or
    /// something that identifies it changed.
    pub fn neighbour(&mut self, info: NeighbourInfo, at: Stamp) -> Option<NeighbourInfo> {
        let identity = |n: &NeighbourInfo| (n.ul_hz, n.mcc, n.mnc, n.la);
        if let Some(known) = self
            .neighbours
            .iter_mut()
            .find(|n| n.info.dl_hz == info.dl_hz)
        {
            let before = identity(&known.info);
            let n = &mut known.info;
            n.ul_hz = info.ul_hz.or(n.ul_hz);
            n.mcc = info.mcc.or(n.mcc);
            n.mnc = info.mnc.or(n.mnc);
            n.la = info.la.or(n.la);
            n.cell_id = info.cell_id.or(n.cell_id);
            n.load = info.load.or(n.load);
            n.synced = info.synced.or(n.synced);
            known.seen = at;
            return (identity(&known.info) != before).then(|| known.info.clone());
        }
        if self.neighbours.len() == MAX_NEIGHBOURS {
            remove_oldest(&mut self.neighbours, |n| n.seen.ms);
        }
        self.neighbours.push(Neighbour {
            info: info.clone(),
            seen: at,
        });
        Some(info)
    }

    #[must_use]
    pub fn has_neighbours(&self) -> bool {
        !self.neighbours.is_empty()
    }

    /// One access assignment reading of a timeslot (1..=4). True when the shown use changed.
    pub fn slot(&mut self, slot: u8, usage: SlotUse, at: Stamp) -> bool {
        let Some(entry) = usize::from(slot)
            .checked_sub(1)
            .and_then(|i| self.slots.get_mut(i))
        else {
            return false;
        };
        let confirmed = entry.last == Some(usage);
        entry.last = Some(usage);
        entry.seen = at;
        if confirmed && entry.shown != Some(usage) {
            entry.shown = Some(usage);
            return true;
        }
        false
    }

    /// The receiver is on another carrier: what was read from the old one goes.
    pub fn retuned(&mut self) {
        self.reset_slots();
        self.channels.clear();
    }

    /// The confirmed use of each timeslot and when it was last read.
    #[must_use]
    pub fn slot_uses(&self) -> [Option<(SlotUse, Stamp)>; 4] {
        std::array::from_fn(|i| self.slots[i].shown.map(|usage| (usage, self.slots[i].seen)))
    }

    /// Forget the timeslot readings (the cell is no longer heard).
    pub fn reset_slots(&mut self) {
        self.slots = Default::default();
    }

    /// The downlink carrier and timeslots just allocated to this usage marker or called party.
    #[must_use]
    pub fn just_allocated(
        &self,
        usage: Option<u32>,
        dst: Option<u32>,
        now: u64,
    ) -> Option<(u32, Vec<u8>)> {
        self.channels
            .iter()
            .filter(|c| {
                let a = &c.allocation;
                !c.seen.older_than(now, ALLOCATION_RACE_MS)
                    && !a.slots.is_empty()
                    && a.direction != Some("uplink")
                    && match (a.usage.map(u32::from), usage) {
                        (Some(a), Some(b)) => a == b,
                        _ => a.ssi.is_some() && a.ssi == dst,
                    }
            })
            .max_by_key(|c| c.seen.ms)
            .map(|c| (c.allocation.dl_hz, c.allocation.slots.clone()))
    }

    /// A channel allocation. One that only names a carrier (the decoder's frequency datagram)
    /// refreshes the detailed ones on it instead of adding a row.
    pub fn allocation(&mut self, allocation: Allocation, at: Stamp) {
        let bare = allocation.ssi.is_none() && allocation.slots.is_empty();
        if bare {
            let mut known = false;
            for c in &mut self.channels {
                if c.allocation.dl_hz == allocation.dl_hz {
                    c.seen = at;
                    known = true;
                }
            }
            if known {
                return;
            }
        } else {
            // The detailed one replaces a row that only knew the carrier.
            self.channels.retain(|c| {
                c.allocation.dl_hz != allocation.dl_hz
                    || c.allocation.ssi.is_some()
                    || !c.allocation.slots.is_empty()
            });
        }
        if let Some(c) = self.channels.iter_mut().find(|c| {
            (c.allocation.dl_hz, c.allocation.ssi, &c.allocation.slots)
                == (allocation.dl_hz, allocation.ssi, &allocation.slots)
        }) {
            c.allocation = allocation;
            c.count += 1;
            c.seen = at;
            return;
        }
        if self.channels.len() == MAX_CHANNELS {
            remove_oldest(&mut self.channels, |c| c.seen.ms);
        }
        self.channels.push(Channel {
            allocation,
            count: 1,
            seen: at,
        });
    }

    /// Note a group or subscriber. SSI 0 is "none".
    pub fn sighting(&mut self, s: Sighting<'_>, at: Stamp) {
        if s.ssi == 0 {
            return;
        }
        let i = self
            .ssis
            .iter()
            .position(|e| e.ssi == s.ssi)
            .unwrap_or_else(|| {
                if self.ssis.len() == MAX_SSIS {
                    remove_oldest(&mut self.ssis, |e| e.seen.ms);
                }
                self.ssis.push(Ssi {
                    ssi: s.ssi,
                    ..Ssi::default()
                });
                self.ssis.len() - 1
            });
        let entry = &mut self.ssis[i];
        if s.kind != SsiKind::Unknown {
            entry.kind = s.kind;
        }
        entry.calls += u64::from(s.call);
        entry.messages += u64::from(s.message);
        entry.partner = s.partner.filter(|p| *p != 0).or(entry.partner);
        if let Some(what) = s.what {
            entry.last = Some(what.to_owned());
        }
        entry.encrypted |= s.encrypted;
        entry.seen = at;
    }

    /// Count a PDU by the name the decoder gave it.
    pub fn pdu(&mut self, name: &str, at: Stamp) {
        if let Some(entry) = self.pdus.iter_mut().find(|p| p.0 == name) {
            entry.1 += 1;
            entry.2 = at;
        } else if self.pdus.len() < MAX_PDUS {
            self.pdus.push((name.chars().take(48).collect(), 1, at));
        }
    }

    pub fn burst(&mut self, now: u64) {
        self.burst_since.get_or_insert(now);
        if self.bursts.len() == MAX_BURSTS {
            self.bursts.pop_front();
        }
        self.bursts.push_back(now);
    }

    /// Time passes: age the lists and average the burst rate.
    pub fn tick(&mut self, now: u64) {
        self.neighbours
            .retain(|n| !n.seen.older_than(now, NEIGHBOUR_MS));
        self.channels
            .retain(|c| !c.seen.older_than(now, CHANNEL_MS));
        self.ssis.retain(|s| !s.seen.older_than(now, SSI_MS));
        for slot in &mut self.slots {
            if slot.seen.older_than(now, SLOT_MS) {
                *slot = Slot::default();
            }
        }
        while self
            .bursts
            .front()
            .is_some_and(|at| now.saturating_sub(*at) >= BURST_WINDOW_MS)
        {
            self.bursts.pop_front();
        }
        if self.bursts.is_empty() {
            self.burst_since = None;
        }
        // Under a second of bursts is no rate.
        self.burst_rate = self.burst_since.and_then(|since| {
            let span = now.saturating_sub(since).min(BURST_WINDOW_MS);
            (span >= 1_000).then(|| (self.bursts.len() as u64 * 1_000 + span / 2) / span)
        });
    }

    /// Bursts per second, averaged; `None` until there is enough to say.
    #[must_use]
    pub fn burst_rate(&self) -> Option<u64> {
        self.burst_rate
    }

    /// Add the lists to the status document.
    pub fn describe(&self, status: &mut Map<String, Value>) {
        let neighbours: Vec<Value> = self
            .neighbours
            .iter()
            .map(|n| {
                let mut data = n.info.describe();
                data.insert("last_seen_unix_ms".into(), json!(n.seen.unix_ms));
                Value::Object(data)
            })
            .collect();
        status.insert("neighbours".into(), Value::Array(neighbours));
        let slots: Vec<Value> = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                let usage = slot.shown?;
                Some(json!({
                    "slot": i + 1,
                    "use": usage.name(),
                    "last_seen_unix_ms": slot.seen.unix_ms,
                }))
            })
            .collect();
        status.insert("slots".into(), Value::Array(slots));
        let channels: Vec<Value> = self
            .channels
            .iter()
            .map(|c| {
                let mut data = c.allocation.describe();
                data.insert("count".into(), json!(c.count));
                data.insert("last_seen_unix_ms".into(), json!(c.seen.unix_ms));
                Value::Object(data)
            })
            .collect();
        status.insert("channels".into(), Value::Array(channels));
        let ssis: Vec<Value> = self
            .ssis
            .iter()
            .map(|s| {
                let mut data = Map::new();
                data.insert("ssi".into(), json!(s.ssi));
                data.insert(
                    "kind".into(),
                    json!(match s.kind {
                        SsiKind::Group => "group",
                        SsiKind::Subscriber => "subscriber",
                        SsiKind::Unknown => "unknown",
                    }),
                );
                data.insert("calls".into(), json!(s.calls));
                data.insert("messages".into(), json!(s.messages));
                if let Some(partner) = s.partner {
                    data.insert("partner".into(), json!(partner));
                }
                if let Some(last) = &s.last {
                    data.insert("last".into(), json!(last));
                }
                if s.encrypted {
                    data.insert("encrypted".into(), json!(true));
                }
                data.insert("last_heard_unix_ms".into(), json!(s.seen.unix_ms));
                Value::Object(data)
            })
            .collect();
        status.insert("ssis".into(), Value::Array(ssis));
        let pdus: Vec<Value> = self
            .pdus
            .iter()
            .map(|(name, count, seen)| {
                json!({ "name": name, "count": count, "last_seen_unix_ms": seen.unix_ms })
            })
            .collect();
        status.insert("pdus".into(), Value::Array(pdus));
    }
}

fn remove_oldest<T>(list: &mut Vec<T>, age: impl Fn(&T) -> u64) {
    if let Some(i) = (0..list.len()).min_by_key(|&i| age(&list[i])) {
        list.remove(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Stamp {
        Stamp {
            ms,
            unix_ms: 1_700_000_000_000 + ms,
        }
    }

    fn doc(s: &Survey) -> Map<String, Value> {
        let mut map = Map::new();
        s.describe(&mut map);
        map
    }

    fn len(s: &Survey, key: &str) -> usize {
        doc(s)[key].as_array().map_or(0, Vec::len)
    }

    fn neighbour(dl_hz: u32) -> NeighbourInfo {
        NeighbourInfo {
            dl_hz,
            ..NeighbourInfo::default()
        }
    }

    #[test]
    fn neighbours_merge_age_out_and_are_capped() {
        let mut s = Survey::default();
        assert!(s.neighbour(neighbour(1), at(0)).is_some());
        // The same again: not news, but seen later.
        assert!(s.neighbour(neighbour(1), at(5_000)).is_none());
        assert_eq!(
            doc(&s)["neighbours"][0]["last_seen_unix_ms"],
            1_700_000_005_000u64
        );
        let mut more = neighbour(1);
        more.la = Some(7);
        more.load = Some(2);
        assert_eq!(s.neighbour(more, at(6_000)).and_then(|n| n.la), Some(7));
        // A report without the extras keeps them.
        assert!(s.neighbour(neighbour(1), at(7_000)).is_none());
        assert_eq!(doc(&s)["neighbours"][0]["load"], 2);
        for i in 0..MAX_NEIGHBOURS as u32 {
            s.neighbour(neighbour(100 + i), at(8_000 + u64::from(i)));
        }
        assert_eq!(len(&s, "neighbours"), MAX_NEIGHBOURS);
        // The longest silent one went.
        assert!(!doc(&s)["neighbours"].to_string().contains("\"dl_hz\":1,"));
        s.tick(9_000 + NEIGHBOUR_MS);
        assert_eq!(len(&s, "neighbours"), 0);
    }

    #[test]
    fn a_slot_changes_when_it_is_read_twice_and_ages_out() {
        let mut s = Survey::default();
        assert!(!s.slot(2, SlotUse::Traffic, at(0)));
        assert!(s.slot(2, SlotUse::Traffic, at(60)));
        // One odd reading does not change it.
        assert!(!s.slot(2, SlotUse::Unallocated, at(120)));
        assert!(!s.slot(2, SlotUse::Traffic, at(180)));
        assert_eq!(doc(&s)["slots"][0]["slot"], 2);
        assert_eq!(doc(&s)["slots"][0]["use"], "traffic");
        assert!(!s.slot(0, SlotUse::Traffic, at(0)));
        assert!(!s.slot(5, SlotUse::Traffic, at(0)));
        s.tick(180 + SLOT_MS);
        assert_eq!(len(&s, "slots"), 0);
    }

    #[test]
    fn allocations_merge_are_capped_and_age_out() {
        let allocation = |dl_hz, ssi, slots: &[u8]| Allocation {
            dl_hz,
            ssi,
            usage: None,
            slots: slots.to_vec(),
            direction: None,
        };
        let mut s = Survey::default();
        s.allocation(allocation(100, None, &[]), at(0));
        s.allocation(allocation(100, Some(9001), &[2]), at(10));
        s.allocation(allocation(100, Some(9001), &[2]), at(20));
        s.allocation(allocation(100, None, &[]), at(30));
        assert_eq!(len(&s, "channels"), 1);
        assert_eq!(doc(&s)["channels"][0]["count"], 2);
        for i in 0..MAX_CHANNELS as u32 {
            s.allocation(allocation(200 + i, Some(i), &[1]), at(40 + u64::from(i)));
        }
        assert_eq!(len(&s, "channels"), MAX_CHANNELS);
        s.tick(100 + CHANNEL_MS);
        assert_eq!(len(&s, "channels"), 0);
    }

    #[test]
    fn groups_and_subscribers_are_counted_capped_and_aged() {
        let mut s = Survey::default();
        s.sighting(
            Sighting {
                ssi: 9001,
                kind: SsiKind::Group,
                call: true,
                partner: Some(17),
                what: Some("call"),
                ..Sighting::default()
            },
            at(0),
        );
        // A later sighting that knows less keeps the kind and the partner.
        s.sighting(
            Sighting {
                ssi: 9001,
                message: true,
                ..Sighting::default()
            },
            at(10),
        );
        let entry = &doc(&s)["ssis"][0];
        assert_eq!(
            (
                entry["kind"].as_str(),
                entry["calls"].as_u64(),
                entry["messages"].as_u64(),
                entry["partner"].as_u64()
            ),
            (Some("group"), Some(1), Some(1), Some(17))
        );
        s.sighting(Sighting::default(), at(10));
        assert_eq!(len(&s, "ssis"), 1);
        for i in 0..MAX_SSIS as u32 {
            s.sighting(
                Sighting {
                    ssi: 100 + i,
                    ..Sighting::default()
                },
                at(20 + u64::from(i)),
            );
        }
        assert_eq!(len(&s, "ssis"), MAX_SSIS);
        assert!(!doc(&s)["ssis"].to_string().contains("9001"));
        s.tick(1_000 + SSI_MS);
        assert_eq!(len(&s, "ssis"), 0);
    }

    #[test]
    fn pdu_names_are_capped() {
        let mut s = Survey::default();
        for i in 0..MAX_PDUS + 5 {
            s.pdu(&format!("D-{i}"), at(0));
        }
        s.pdu("D-0", at(1));
        assert_eq!(len(&s, "pdus"), MAX_PDUS);
        assert_eq!(doc(&s)["pdus"][0]["count"], 2);
    }

    #[test]
    fn the_burst_rate_is_an_average_of_the_last_seconds() {
        let mut s = Survey::default();
        // 50 bursts per second for ten seconds.
        for i in 0..500 {
            s.burst(1_000 + i * 20);
        }
        s.tick(1_000 + 500 * 20);
        assert_eq!(s.burst_rate(), Some(50));
        s.tick(1_000 + 500 * 20 + BURST_WINDOW_MS);
        assert_eq!(s.burst_rate(), None);
    }

    #[test]
    fn a_new_cell_drops_what_belonged_to_the_old_one() {
        let mut s = Survey::default();
        s.neighbour(neighbour(1), at(0));
        s.pdu("D-INFO", at(0));
        s.sighting(
            Sighting {
                ssi: 5,
                ..Sighting::default()
            },
            at(0),
        );
        s.new_cell(false);
        assert_eq!(
            (len(&s, "neighbours"), len(&s, "pdus"), len(&s, "ssis")),
            (0, 0, 1)
        );
        s.new_cell(true);
        assert_eq!(len(&s, "ssis"), 0);
    }
}
