//! What the channel and its system told besides calls: radios and talkgroups heard, data
//! transfers, text messages, positions, and the trunking signalling. Pure; `call` feeds it.
//! Every list is capped and ages out.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value, json};

use super::call::Emit;
use super::lines::{DataHeader, Detail, Grant, Lsn, Neighbour, Position, Site};

pub const ID_TTL_MS: u64 = 3_600_000;
pub const MAX_IDS: usize = 100;
const GRANT_TTL_MS: u64 = 60_000;
const MAX_GRANTS: usize = 16;
const SITE_TTL_MS: u64 = 600_000;
const MAX_NEIGHBOURS: usize = 32;
const LSN_TTL_MS: u64 = 10_000;
/// A transfer header or address line says who the following text or position belongs to this long.
const TRANSFER_MS: u64 = 5_000;
/// The lines that complete a position follow at once.
const POSITION_MS: u64 = 300;

/// A radio or talkgroup.
#[derive(Clone, Debug, Default)]
struct Entry {
    kind: &'static str,
    calls: u64,
    messages: u64,
    partner: Option<u32>,
    last: &'static str,
    encrypted: bool,
    alias: Option<String>,
    position: Option<Value>,
    seen: u64,
    seen_unix_ms: u64,
}

/// A data transfer on a slot.
#[derive(Clone, Debug, Default)]
pub struct Transfer {
    pub src: Option<u32>,
    pub dst: Option<u32>,
    pub group: Option<bool>,
    pub encrypted: bool,
    /// Wall clock of its first line; names the timeline segment.
    pub since_unix_ms: u64,
    at: u64,
}

/// Monotonic and wall clock of the line being handled.
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub now: u64,
    pub unix_ms: u64,
}

#[derive(Default)]
pub struct Survey {
    ids: BTreeMap<u32, Entry>,
    site: Option<(Site, u64)>,
    neighbours: Vec<(Neighbour, u64, u64)>,
    lsns: Vec<(Lsn, u64)>,
    grants: Vec<(Grant, u64, u64, u64)>,
    /// What the title line of a grant said.
    grant_kind: Option<(bool, bool, u64)>,
    transfers: [Option<Transfer>; 2],
    pending: Option<(Position, u8, Option<u32>, Stamp)>,
    /// Events already published, so that repeats on the air do not repeat them.
    recent: VecDeque<(String, u64)>,
    messages: u64,
}

fn put(data: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        data.insert(key.into(), value);
    }
}

/// `TG 91` or `1200001`.
pub fn target(dst: u32, group: Option<bool>) -> String {
    if group == Some(true) {
        format!("TG {dst}")
    } else {
        dst.to_string()
    }
}

fn position_json(p: &Position) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("lat".into(), json!(p.lat));
    data.insert("lon".into(), json!(p.lon));
    data.insert("source".into(), json!(p.source));
    put(&mut data, "speed_kmh", p.speed_kmh.map(|v| json!(v)));
    put(&mut data, "course_deg", p.course_deg.map(|v| json!(v)));
    put(&mut data, "accuracy_m", p.accuracy_m.map(|v| json!(v)));
    put(&mut data, "altitude_m", p.altitude_m.map(|v| json!(v)));
    data
}

impl Survey {
    fn first_time(&mut self, key: String, window: u64, now: u64) -> bool {
        self.recent
            .retain(|(_, at)| now.saturating_sub(*at) < GRANT_TTL_MS);
        if let Some(entry) = self.recent.iter_mut().find(|(k, _)| *k == key)
            && now.saturating_sub(entry.1) < window
        {
            // It goes on as long as it is repeated.
            entry.1 = now;
            return false;
        }
        self.recent.retain(|(k, _)| *k != key);
        if self.recent.len() >= 64 {
            self.recent.pop_front();
        }
        self.recent.push_back((key, now));
        true
    }

    fn entry(&mut self, id: u32, kind: &'static str, at: Stamp) -> &mut Entry {
        if !self.ids.contains_key(&id)
            && self.ids.len() >= MAX_IDS
            && let Some(oldest) = self.ids.iter().min_by_key(|(_, e)| e.seen).map(|(k, _)| *k)
        {
            self.ids.remove(&oldest);
        }
        let entry = self.ids.entry(id).or_insert_with(|| Entry {
            kind: "unknown",
            last: "",
            ..Entry::default()
        });
        if kind != "unknown" {
            entry.kind = kind;
        }
        entry.seen = at.now;
        entry.seen_unix_ms = at.unix_ms;
        entry
    }

    /// Someone (`src`) addresses a radio or talkgroup (`dst`).
    pub fn heard(
        &mut self,
        src: Option<u32>,
        dst: Option<u32>,
        group: Option<bool>,
        what: &'static str,
        encrypted: bool,
        at: Stamp,
    ) {
        let kind = match group {
            Some(true) => "group",
            Some(false) => "subscriber",
            None => "unknown",
        };
        if let Some(id) = src.filter(|v| *v > 0) {
            let e = self.entry(id, "subscriber", at);
            e.partner = dst.or(e.partner);
            e.last = what;
            e.encrypted = encrypted;
        }
        if let Some(id) = dst.filter(|v| *v > 0) {
            let e = self.entry(id, kind, at);
            e.partner = src.or(e.partner);
            e.last = what;
            e.encrypted = encrypted;
        }
    }

    pub fn count_call(&mut self, src: Option<u32>, dst: Option<u32>) {
        for id in [src, dst].into_iter().flatten() {
            if let Some(e) = self.ids.get_mut(&id) {
                e.calls += 1;
            }
        }
    }

    pub fn alias(&mut self, id: u32, alias: &str, at: Stamp) {
        self.entry(id, "subscriber", at).alias = Some(alias.to_owned());
    }

    pub fn alias_of(&self, id: u32) -> Option<&str> {
        self.ids.get(&id).and_then(|e| e.alias.as_deref())
    }

    #[must_use]
    pub fn transfer(&self, lane: usize, now: u64) -> Option<&Transfer> {
        self.transfers[lane]
            .as_ref()
            .filter(|t| now.saturating_sub(t.at) < TRANSFER_MS)
    }

    fn transfer_mut(&mut self, lane: usize, at: Stamp) -> &mut Transfer {
        if self.transfer(lane, at.now).is_none() {
            self.transfers[lane] = Some(Transfer {
                since_unix_ms: at.unix_ms,
                ..Transfer::default()
            });
        }
        let transfer = self.transfers[lane].get_or_insert_default();
        transfer.at = at.now;
        transfer
    }

    pub fn address(&mut self, lane: usize, source: bool, id: u32, at: Stamp) {
        let transfer = self.transfer_mut(lane, at);
        // The ID in an IP address is a fallback: the data header names the radios themselves.
        let known = if source {
            &mut transfer.src
        } else {
            &mut transfer.dst
        };
        known.get_or_insert(id);
    }

    pub fn data_encrypted(&mut self, lane: usize, at: Stamp) {
        self.transfer_mut(lane, at).encrypted = true;
    }

    pub fn data(&mut self, lane: usize, mode: &str, header: &DataHeader, at: Stamp) -> Vec<Emit> {
        let transfer = self.transfer_mut(lane, at);
        transfer.src = header.src;
        transfer.dst = header.dst;
        transfer.group = header.group;
        self.heard(header.src, header.dst, header.group, "data", false, at);
        let key = format!("data {:?} {:?} {}", header.src, header.dst, header.delivery);
        if !self.first_time(key, 2_000, at.now) {
            return Vec::new();
        }
        let mut data = Map::new();
        data.insert("mode".into(), json!(mode));
        data.insert("slot".into(), json!(lane + 1));
        put(&mut data, "src", header.src.map(|v| json!(v)));
        put(&mut data, "dst", header.dst.map(|v| json!(v)));
        put(&mut data, "group", header.group.map(|v| json!(v)));
        data.insert("delivery".into(), json!(header.delivery));
        let who = header.src.map_or_else(|| "?".to_owned(), |v| v.to_string());
        let whom = header
            .dst
            .map_or_else(|| "?".to_owned(), |v| target(v, header.group));
        data.insert("summary".into(), json!(format!("data {who} -> {whom}")));
        vec![Emit {
            kind: "dsd.data",
            data: Value::Object(data),
        }]
    }

    pub fn message(&mut self, lane: usize, mode: &str, text: &str, at: Stamp) -> Vec<Emit> {
        let transfer = self.transfer(lane, at.now).cloned().unwrap_or_default();
        let key = format!("text {:?} {:?} {text}", transfer.src, transfer.dst);
        if !self.first_time(key, 10_000, at.now) {
            return Vec::new();
        }
        self.messages += 1;
        self.heard(
            transfer.src,
            transfer.dst,
            transfer.group,
            "message",
            false,
            at,
        );
        if let Some(e) = transfer.src.and_then(|id| self.ids.get_mut(&id)) {
            e.messages += 1;
        }
        let mut data = Map::new();
        data.insert("mode".into(), json!(mode));
        data.insert("slot".into(), json!(lane + 1));
        put(&mut data, "src", transfer.src.map(|v| json!(v)));
        put(&mut data, "dst", transfer.dst.map(|v| json!(v)));
        put(&mut data, "group", transfer.group.map(|v| json!(v)));
        data.insert("text".into(), json!(text));
        let summary = match (transfer.src, transfer.dst) {
            (Some(src), Some(dst)) => format!("{src} -> {}: {text}", target(dst, transfer.group)),
            _ => text.to_owned(),
        };
        data.insert("summary".into(), json!(summary));
        vec![Emit {
            kind: "dsd.message",
            data: Value::Object(data),
        }]
    }

    /// Keep the position until the lines that complete it are in; `id` is the radio it belongs
    /// to unless the line names one.
    pub fn position(&mut self, position: Position, lane: usize, id: Option<u32>, at: Stamp) {
        let id = position
            .id
            .or(id)
            .or_else(|| self.transfer(lane, at.now).and_then(|t| t.src));
        self.pending = Some((position, lane as u8, id, at));
    }

    pub fn detail(&mut self, detail: Detail) {
        if let Some((p, ..)) = &mut self.pending {
            match detail {
                Detail::Speed(v) => p.speed_kmh = Some(v),
                Detail::Course(v) => p.course_deg = Some(v),
                Detail::Accuracy(v) => p.accuracy_m = Some(v),
                Detail::Altitude(v) => p.altitude_m = Some(v),
            }
        }
    }

    /// The radio and position waiting to be published, when `due`.
    pub fn flush(&mut self, mode: &str, now: u64, due: bool) -> Vec<Emit> {
        if self
            .pending
            .as_ref()
            .is_none_or(|(.., at)| !due && now.saturating_sub(at.now) < POSITION_MS)
        {
            return Vec::new();
        }
        let Some((position, lane, id, at)) = self.pending.take() else {
            return Vec::new();
        };
        let fields = position_json(&position);
        if let Some(id) = id.filter(|v| *v > 0) {
            let entry = self.entry(id, "subscriber", at);
            entry.position = Some(Value::Object(fields.clone()));
            entry.last = "position";
        }
        let key = format!("pos {id:?} {:.5} {:.5}", position.lat, position.lon);
        if !self.first_time(key, GRANT_TTL_MS, at.now) {
            return Vec::new();
        }
        let mut data = fields;
        data.insert("mode".into(), json!(mode));
        data.insert("slot".into(), json!(lane + 1));
        put(&mut data, "id", id.map(|v| json!(v)));
        let who = id.map_or_else(|| "?".to_owned(), |v| v.to_string());
        data.insert(
            "summary".into(),
            json!(format!(
                "position {who}: {:.5}, {:.5}",
                position.lat, position.lon
            )),
        );
        vec![Emit {
            kind: "dsd.position",
            data: Value::Object(data),
        }]
    }

    #[must_use]
    pub fn position_of(&self, id: u32) -> Option<&Value> {
        self.ids.get(&id).and_then(|e| e.position.as_ref())
    }

    pub fn grant_kind(&mut self, group: bool, data: bool, at: Stamp) {
        self.grant_kind = Some((group, data, at.now));
    }

    pub fn grant(&mut self, lane: usize, mode: &str, mut grant: Grant, at: Stamp) -> Vec<Emit> {
        if let Some((group, data, then)) = self.grant_kind.take()
            && at.now.saturating_sub(then) < 1_000
        {
            grant.group = grant.group.or(Some(group));
            grant.data |= data;
        }
        self.heard(grant.src, grant.dst, grant.group, "grant", false, at);
        let same =
            |g: &Grant| (g.lcn, g.ts, g.dst, g.src) == (grant.lcn, grant.ts, grant.dst, grant.src);
        let count = match self.grants.iter().position(|(g, ..)| same(g)) {
            Some(i) => self.grants.remove(i).1 + 1,
            None => 1,
        };
        if self.grants.len() >= MAX_GRANTS {
            self.grants.remove(0);
        }
        self.grants.push((grant.clone(), count, at.now, at.unix_ms));
        let key = format!(
            "grant {:?} {:?} {:?} {:?}",
            grant.lcn, grant.ts, grant.dst, grant.src
        );
        if !self.first_time(key, 10_000, at.now) {
            return Vec::new();
        }
        let mut data = grant_json(&grant);
        data.insert("mode".into(), json!(mode));
        data.insert("slot".into(), json!(lane + 1));
        let whom = grant
            .dst
            .map_or_else(|| "?".to_owned(), |v| target(v, grant.group));
        let lcn = grant
            .lcn
            .map_or_else(String::new, |v| format!(" on channel {v}"));
        data.insert("summary".into(), json!(format!("grant to {whom}{lcn}")));
        vec![Emit {
            kind: "dsd.grant",
            data: Value::Object(data),
        }]
    }

    /// Returns the event when the system says something new about itself.
    pub fn site(&mut self, mode: &str, news: Site, at: Stamp) -> (Vec<Emit>, bool) {
        let mut merged = match &self.site {
            Some((old, _)) if old.system == news.system => old.clone(),
            _ => Site {
                system: news.system,
                ..Site::default()
            },
        };
        let before = merged.clone();
        merged.model = news.model.or(merged.model);
        merged.net = news.net.or(merged.net);
        merged.site = news.site.or(merged.site);
        merged.syscode = news.syscode.or(merged.syscode);
        merged.rest_lsn = news.rest_lsn.or(merged.rest_lsn);
        let new = self
            .site
            .as_ref()
            .is_none_or(|(s, _)| s.system != news.system);
        // The rest channel moves all the time; the identity rarely.
        let identity = new
            || (&before.model, before.net, &before.site, &before.syscode)
                != (&merged.model, merged.net, &merged.site, &merged.syscode);
        let changed = new || before != merged;
        self.site = Some((merged.clone(), at.now));
        if !identity {
            return (Vec::new(), changed);
        }
        let mut data = site_json(&merged);
        data.insert("mode".into(), json!(mode));
        let mut summary = merged.system.to_owned();
        if let Some(net) = merged.net {
            summary.push_str(&format!(" net {net}"));
        }
        if let Some(site) = &merged.site {
            summary.push_str(&format!(" site {site}"));
        }
        data.insert("summary".into(), json!(summary));
        (
            vec![Emit {
                kind: "dsd.site",
                data: Value::Object(data),
            }],
            true,
        )
    }

    /// True when a neighbour is new.
    pub fn neighbours(&mut self, list: Vec<Neighbour>, at: Stamp) -> bool {
        let mut new = false;
        // A system that only names its neighbours has still said what it is.
        if let Some(n) = list.first()
            && self.site.as_ref().is_none_or(|(s, _)| s.system == n.system)
        {
            let site = self.site.take().map_or_else(
                || Site {
                    system: n.system,
                    ..Site::default()
                },
                |(s, _)| s,
            );
            self.site = Some((site, at.now));
        }
        for n in list {
            let same = |o: &Neighbour| (o.system, o.net, &o.site) == (n.system, n.net, &n.site);
            match self.neighbours.iter().position(|(o, ..)| same(o)) {
                Some(i) => self.neighbours[i] = (n, at.now, at.unix_ms),
                None => {
                    if self.neighbours.len() >= MAX_NEIGHBOURS {
                        self.neighbours.remove(0);
                    }
                    self.neighbours.push((n, at.now, at.unix_ms));
                    new = true;
                }
            }
        }
        new
    }

    /// True when the state of a logical slot changed.
    pub fn lsns(&mut self, list: Vec<Lsn>, at: Stamp) -> bool {
        let mut changed = false;
        for lsn in list {
            match self.lsns.iter_mut().find(|(o, _)| o.lsn == lsn.lsn) {
                Some(entry) => {
                    let mut lsn = lsn;
                    // The status list only says "busy"; a bank line has named it.
                    if lsn.usage == "busy" && entry.0.usage == "private" && entry.0.id == lsn.id {
                        lsn.usage = "private";
                    }
                    changed |= entry.0 != lsn;
                    *entry = (lsn, at.now);
                }
                None => {
                    self.lsns.push((lsn, at.now));
                    changed = true;
                }
            }
        }
        self.lsns.sort_by_key(|(l, _)| l.lsn);
        changed
    }

    /// Forget what is too old. True when something went.
    pub fn expire(&mut self, now: u64) -> bool {
        let count = self.count();
        self.ids
            .retain(|_, e| now.saturating_sub(e.seen) < ID_TTL_MS);
        self.grants
            .retain(|(_, _, at, _)| now.saturating_sub(*at) < GRANT_TTL_MS);
        self.neighbours
            .retain(|(_, at, _)| now.saturating_sub(*at) < SITE_TTL_MS);
        self.lsns
            .retain(|(_, at)| now.saturating_sub(*at) < LSN_TTL_MS);
        if self
            .site
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_sub(*at) >= SITE_TTL_MS)
        {
            self.site = None;
        }
        count != self.count()
    }

    fn count(&self) -> usize {
        self.ids.len()
            + self.grants.len()
            + self.neighbours.len()
            + self.lsns.len()
            + usize::from(self.site.is_some())
    }

    /// Add `messages`, `ids`, `site` and `channels` to the status document.
    pub fn describe(&self, status: &mut Value) {
        status["messages"] = json!(self.messages);
        let mut ids: Vec<(&u32, &Entry)> = self.ids.iter().collect();
        ids.sort_by_key(|(_, e)| std::cmp::Reverse(e.seen));
        status["ids"] = ids
            .into_iter()
            .map(|(id, e)| {
                let mut data = Map::new();
                data.insert("id".into(), json!(id));
                data.insert("kind".into(), json!(e.kind));
                data.insert("calls".into(), json!(e.calls));
                data.insert("messages".into(), json!(e.messages));
                put(&mut data, "partner", e.partner.map(|v| json!(v)));
                if !e.last.is_empty() {
                    data.insert("last".into(), json!(e.last));
                }
                data.insert("encrypted".into(), json!(e.encrypted));
                put(&mut data, "alias", e.alias.clone().map(Value::from));
                put(&mut data, "position", e.position.clone());
                data.insert("last_heard_unix_ms".into(), json!(e.seen_unix_ms));
                Value::Object(data)
            })
            .collect::<Vec<_>>()
            .into();
        if let Some((site, _)) = &self.site {
            let mut data = site_json(site);
            if !self.neighbours.is_empty() {
                let list: Vec<Value> = self
                    .neighbours
                    .iter()
                    .filter(|(n, ..)| n.system == site.system)
                    .map(|(n, _, seen)| {
                        let mut d = Map::new();
                        d.insert("site".into(), json!(n.site));
                        put(&mut d, "net", n.net.map(|v| json!(v)));
                        put(&mut d, "rest_lsn", n.rest_lsn.map(|v| json!(v)));
                        d.insert("last_seen_unix_ms".into(), json!(seen));
                        Value::Object(d)
                    })
                    .collect();
                data.insert("neighbours".into(), list.into());
            }
            if !self.lsns.is_empty() {
                let list: Vec<Value> = self
                    .lsns
                    .iter()
                    .map(|(l, _)| {
                        let mut d = Map::new();
                        d.insert("lsn".into(), json!(l.lsn));
                        d.insert("use".into(), json!(l.usage));
                        put(&mut d, "id", l.id.map(|v| json!(v)));
                        Value::Object(d)
                    })
                    .collect();
                data.insert("lsns".into(), list.into());
            }
            status["site"] = Value::Object(data);
        }
        status["channels"] = self
            .grants
            .iter()
            .map(|(g, count, _, unix_ms)| {
                let mut data = grant_json(g);
                data.insert("count".into(), json!(count));
                data.insert("last_seen_unix_ms".into(), json!(unix_ms));
                Value::Object(data)
            })
            .collect::<Vec<_>>()
            .into();
    }
}

fn grant_json(g: &Grant) -> Map<String, Value> {
    let mut data = Map::new();
    put(&mut data, "lcn", g.lcn.map(|v| json!(v)));
    put(&mut data, "ts", g.ts.map(|v| json!(v)));
    put(&mut data, "src", g.src.map(|v| json!(v)));
    put(&mut data, "dst", g.dst.map(|v| json!(v)));
    put(&mut data, "group", g.group.map(|v| json!(v)));
    data.insert("data".into(), json!(g.data));
    data.insert("emergency".into(), json!(g.emergency));
    data
}

fn site_json(site: &Site) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("system".into(), json!(site.system));
    put(&mut data, "model", site.model.clone().map(Value::from));
    put(&mut data, "net", site.net.map(|v| json!(v)));
    put(&mut data, "site", site.site.clone().map(Value::from));
    put(&mut data, "syscode", site.syscode.clone().map(Value::from));
    put(&mut data, "rest_lsn", site.rest_lsn.map(|v| json!(v)));
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_of_a_packet_only_fills_what_the_header_left_open() {
        let at = Stamp { now: 1, unix_ms: 1 };
        let mut survey = Survey::default();
        let header = DataHeader {
            slot: Some(1),
            src: Some(100),
            dst: None,
            group: None,
            delivery: "unconfirmed",
            text: None,
        };
        survey.data(0, "dmr", &header, at);
        survey.address(0, true, 7, at);
        survey.address(0, false, 8, at);
        let transfer = survey.transfer(0, 1).expect("transfer");
        assert_eq!((transfer.src, transfer.dst), (Some(100), Some(8)));
    }
}
