//! What each timeslot carried lately: segments of the last [`KEEP_MS`]. Pure; times are Unix ms.
//! A lane (a downlink timeslot, or a direct mode channel) has at most one open segment. A gap is
//! a gap: a segment ends when its source was last heard, nothing is filled in.

use std::collections::VecDeque;

use serde_json::{Map, Value, json};

/// Finished segments older than this are dropped.
pub const KEEP_MS: u64 = 120_000;
/// Segments kept, open ones included.
pub const MAX_SEGMENTS: usize = 200;
/// A wall clock this far behind what was seen has been set back.
const STEP_MS: u64 = 2_000;

/// The call in a segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InCall {
    pub call: String,
    pub dst: Option<u32>,
    pub talker: Option<u32>,
    pub encrypted: bool,
}

/// What a lane carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub slot: u8,
    /// Direct mode channel, "A" or "B".
    pub channel: Option<&'static str>,
    pub usage: &'static str,
    pub call: Option<InCall>,
}

impl Content {
    /// Whether `news` only says more about the same thing (the parties of a call that were not
    /// known yet, or that it is encrypted), so the segment goes on.
    fn completed_by(&self, news: &Content) -> bool {
        if (self.slot, self.channel, self.usage) != (news.slot, news.channel, news.usage) {
            return false;
        }
        match (&self.call, &news.call) {
            (None, None) => true,
            (Some(old), Some(new)) => {
                old.call == new.call
                    && (old.dst.is_none() || old.dst == new.dst)
                    && (old.talker.is_none() || old.talker == new.talker)
                    && (!old.encrypted || new.encrypted)
            }
            _ => false,
        }
    }
}

struct Segment {
    content: Content,
    from: u64,
    to: Option<u64>,
    /// Latest time the content was confirmed.
    seen: u64,
}

#[derive(Default)]
pub struct Timeline {
    open: Vec<(usize, Segment)>,
    done: VecDeque<Segment>,
    /// The latest time seen.
    latest: u64,
}

impl Timeline {
    /// The time is `now`. A clock that was set back takes the history with it, so that no segment
    /// overlaps another or lies in the future. Returns the time to use.
    pub fn advance(&mut self, now: u64) -> u64 {
        if now.saturating_add(STEP_MS) < self.latest {
            let back = self.latest - now;
            let open = self.open.iter_mut().map(|(_, s)| s);
            for segment in self.done.iter_mut().chain(open) {
                segment.from = segment.from.saturating_sub(back);
                segment.to = segment.to.map(|to| to.saturating_sub(back));
                segment.seen = segment.seen.saturating_sub(back);
            }
            self.latest = now;
        }
        self.latest = self.latest.max(now);
        self.latest
    }

    /// Lane `lane` carries `content`, confirmed at `seen`; a change took effect at `now`.
    /// True when the timeline changed.
    pub fn set(&mut self, lane: usize, content: Content, seen: u64, now: u64) -> bool {
        let now = self.advance(now);
        let seen = seen.min(now);
        if let Some((_, segment)) = self.open.iter_mut().find(|(l, _)| *l == lane) {
            if segment.content.completed_by(&content) {
                segment.seen = segment.seen.max(seen);
                let changed = segment.content != content;
                segment.content = content;
                return changed;
            }
            self.close(lane, now);
        }
        self.open.push((
            lane,
            Segment {
                content,
                from: now,
                to: None,
                seen,
            },
        ));
        true
    }

    /// End the open segment of `lane` at `to`. True when there was one.
    pub fn close(&mut self, lane: usize, to: u64) -> bool {
        let Some(i) = self.open.iter().position(|(l, _)| *l == lane) else {
            return false;
        };
        let (_, mut segment) = self.open.remove(i);
        segment.to = Some(to.min(self.latest).max(segment.from));
        if self.done.len() >= MAX_SEGMENTS - 4 {
            self.done.pop_front();
        }
        self.done.push_back(segment);
        true
    }

    /// The source of `lane` fell silent: end its segment where it was last confirmed.
    pub fn lose(&mut self, lane: usize) -> bool {
        match self.open.iter().find(|(l, _)| *l == lane) {
            Some((_, segment)) => {
                let seen = segment.seen;
                self.close(lane, seen)
            }
            None => false,
        }
    }

    pub fn clear(&mut self) -> bool {
        let had = !self.open.is_empty() || !self.done.is_empty();
        self.open.clear();
        self.done.clear();
        had
    }

    pub fn prune(&mut self, now: u64) {
        self.done
            .retain(|s| s.to.is_some_and(|to| now.saturating_sub(to) < KEEP_MS));
    }

    #[must_use]
    pub fn describe(&self) -> Vec<Value> {
        let mut all: Vec<&Segment> = self
            .done
            .iter()
            .chain(self.open.iter().map(|(_, s)| s))
            .collect();
        all.sort_by_key(|s| (s.content.slot, s.content.channel, s.from));
        all.into_iter()
            .map(|s| {
                let mut data = Map::new();
                data.insert("slot".into(), json!(s.content.slot));
                if let Some(channel) = s.content.channel {
                    data.insert("mode".into(), json!("dmo"));
                    data.insert("channel".into(), json!(channel));
                }
                data.insert("use".into(), json!(s.content.usage));
                data.insert("from_unix_ms".into(), json!(s.from));
                if let Some(to) = s.to {
                    data.insert("to_unix_ms".into(), json!(to));
                }
                if let Some(call) = &s.content.call {
                    data.insert("call".into(), json!(call.call));
                    if let Some(dst) = call.dst {
                        data.insert("dst".into(), json!(dst));
                    }
                    if let Some(talker) = call.talker {
                        data.insert("talker".into(), json!(talker));
                    }
                    data.insert("encrypted".into(), json!(call.encrypted));
                }
                Value::Object(data)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traffic(call: Option<(&str, Option<u32>)>) -> Content {
        Content {
            slot: 2,
            channel: None,
            usage: "traffic",
            call: call.map(|(id, talker)| InCall {
                call: id.to_owned(),
                dst: Some(9001),
                talker,
                encrypted: false,
            }),
        }
    }

    #[test]
    fn segments_split_on_changes_but_not_on_completions() {
        let mut t = Timeline::default();
        assert!(t.set(1, traffic(Some(("a", None))), 10, 10));
        assert!(t.set(1, traffic(Some(("a", Some(1)))), 20, 20));
        assert!(!t.set(1, traffic(Some(("a", Some(1)))), 30, 30));
        assert!(t.set(1, traffic(Some(("a", Some(2)))), 40, 40));
        assert!(t.lose(1));
        let d = t.describe();
        assert_eq!(d.len(), 2);
        assert_eq!(
            (d[0]["from_unix_ms"].as_u64(), d[0]["to_unix_ms"].as_u64()),
            (Some(10), Some(40))
        );
        assert_eq!(d[0]["talker"], 1);
        assert_eq!(d[1]["to_unix_ms"], 40);
    }

    #[test]
    fn a_clock_set_back_leaves_no_overlap_and_nothing_in_the_future() {
        let mut t = Timeline::default();
        t.set(0, traffic(Some(("a", None))), 100_000, 100_000);
        t.set(0, traffic(Some(("b", None))), 110_000, 110_000);
        // An hour is not needed: 50 s back.
        t.set(0, traffic(Some(("c", None))), 60_000, 60_000);
        let d = t.describe();
        let times: Vec<_> = d
            .iter()
            .map(|s| (s["from_unix_ms"].as_u64(), s["to_unix_ms"].as_u64()))
            .collect();
        assert_eq!(
            times,
            [
                (Some(50_000), Some(60_000)),
                (Some(60_000), Some(60_000)),
                (Some(60_000), None)
            ]
        );
    }

    #[test]
    fn old_segments_age_out_and_the_number_is_capped() {
        let mut t = Timeline::default();
        for i in 0..500u64 {
            t.set(0, traffic(Some((&i.to_string(), None))), i, i);
        }
        assert!(t.describe().len() <= MAX_SEGMENTS);
        t.prune(499 + KEEP_MS);
        assert_eq!(t.describe().len(), 1, "the open one stays");
    }
}
