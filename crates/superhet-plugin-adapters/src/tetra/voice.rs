//! Which conversation is heard. The codec is stateful and takes one stream, so exactly one call's
//! voice blocks reach it; this picks the call. Pure: fed with every block that could be played,
//! it answers whether this one goes to the codec (`docs/plugins-tetra.md`, "Which call you hear").

use serde_json::{Map, Value, json};

/// How long `auto` keeps waiting for the conversation it just heard before it takes another.
pub const HANG_MS: u64 = 3_000;
/// A call whose last voice block is older than this is not a candidate to switch to.
const FRESH_MS: u64 = 1_000;
/// Longest block or preference list.
pub const MAX_LIST: usize = 64;
const MAX_SSI: u64 = 0x00ff_ffff;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rule {
    /// Keep the current call to its end plus [`HANG_MS`], then the next clear one by priority.
    #[default]
    Auto,
    /// Only the call on this downlink timeslot (1..=4).
    Slot(u8),
    /// Only calls this group or subscriber takes part in.
    Ssi(u32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub rule: Rule,
    /// Groups and subscribers never heard.
    pub blocked: Vec<u32>,
    /// Groups and subscribers that go first when there is a choice, in this order.
    pub preferred: Vec<u32>,
}

impl Selection {
    /// `{"mode": "auto" | "slot" | "ssi", "slot"?, "ssi"?, "blocked"?, "preferred"?}`: the
    /// complete selection, as in the instance config and in the control message.
    ///
    /// # Errors
    /// An unknown member, a missing or out of range value, or too long a list.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let object = value.as_object().ok_or("voice must be an object")?;
        // JSON Schema calls 2.0 an integer, so it is one here.
        let integer = |v: &Value| {
            v.as_u64().or_else(|| {
                v.as_f64()
                    .filter(|f| f.fract() == 0.0 && (0.0..=MAX_SSI as f64).contains(f))
                    .map(|f| f as u64)
            })
        };
        let number = |key: &str, max: u64| {
            object
                .get(key)
                .and_then(integer)
                .filter(|v| (1..=max).contains(v))
                .ok_or_else(|| format!("voice.{key} must be a number from 1 to {max}"))
        };
        let list = |key: &str| match object.get(key) {
            None => Ok(Vec::new()),
            Some(value) => value
                .as_array()
                .filter(|a| a.len() <= MAX_LIST)
                .and_then(|a| {
                    a.iter()
                        .map(|v| {
                            integer(v)
                                .filter(|v| (1..=MAX_SSI).contains(v))
                                .and_then(|v| u32::try_from(v).ok())
                        })
                        .collect::<Option<Vec<u32>>>()
                })
                .ok_or_else(|| format!("voice.{key} must be a list of at most {MAX_LIST} SSIs")),
        };
        let mode = object.get("mode").and_then(Value::as_str);
        let rule = match mode {
            Some("auto") => Rule::Auto,
            Some("slot") => Rule::Slot(u8::try_from(number("slot", 4)?).unwrap_or(1)),
            Some("ssi") => Rule::Ssi(u32::try_from(number("ssi", MAX_SSI)?).unwrap_or(1)),
            _ => return Err("voice.mode must be \"auto\", \"slot\" or \"ssi\"".to_owned()),
        };
        for key in object.keys() {
            let known = match key.as_str() {
                "mode" | "blocked" | "preferred" => true,
                "slot" => matches!(rule, Rule::Slot(_)),
                "ssi" => matches!(rule, Rule::Ssi(_)),
                _ => false,
            };
            if !known {
                return Err(format!("unknown or misplaced voice member {key:?}"));
            }
        }
        Ok(Self {
            rule,
            blocked: list("blocked")?,
            preferred: list("preferred")?,
        })
    }
}

/// A call on the air as the selector sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    pub call: String,
    pub dst: Option<u32>,
    pub src: Option<u32>,
    pub talker: Option<u32>,
    /// 0 when not announced.
    pub priority: u8,
    /// Downlink timeslots of this carrier the call is known to be on; empty when unknown.
    pub slots: Vec<u8>,
    /// Encrypted and the instance withholds such audio.
    pub withheld: bool,
}

impl Candidate {
    fn parties(&self) -> impl Iterator<Item = u32> + '_ {
        [self.dst, self.src, self.talker].into_iter().flatten()
    }
}

/// Whether `next` goes on the conversation of `last`: to the same group or subscriber, or the
/// answer of an individual call, with the two parties the other way round.
fn follows(next: &Candidate, last: &Candidate) -> bool {
    let same = |a: Option<u32>, b: Option<u32>| a.is_some() && a == b;
    same(next.dst, last.dst) || (same(next.dst, last.src) && same(next.src, last.dst))
}

struct Current {
    /// The call as its latest block showed it.
    heard: Candidate,
    /// Its latest voice block.
    voice: u64,
    ended: Option<u64>,
}

#[derive(Default)]
pub struct Selector {
    selection: Selection,
    current: Option<Current>,
    /// Calls whose voice arrives, with the time of the first and the latest block.
    fresh: Vec<(Candidate, u64, u64)>,
    /// What `take_changed` saw last: the current call, whether it ended, whether it is waited for.
    reported: (Option<String>, bool, bool),
}

impl Selector {
    #[must_use]
    pub fn new(selection: Selection) -> Self {
        Self {
            selection,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// A new transmission on the channel of the call `auto` is on is heard at once: the hang
    /// time is for calls on other slots. For channels where a slot carries one transmission at a
    /// time and nothing says which belongs to which conversation (DMR).
    pub fn take_over(&mut self, candidate: &Candidate, now: u64) {
        let replaces = self.selection.rule == Rule::Auto
            && !candidate.withheld
            && self.wants(candidate)
            && self.current.as_ref().is_some_and(|c| {
                c.heard.call != candidate.call && c.heard.slots == candidate.slots
            });
        if replaces {
            self.take(candidate, now);
        }
    }

    /// What was offered as `from` turns out to be the call `to`: its set-up arrived late.
    pub fn rename(&mut self, from: &str, to: &str) {
        let heard = self.current.iter_mut().map(|c| &mut c.heard);
        for call in heard.chain(self.fresh.iter_mut().map(|(c, ..)| c)) {
            if call.call == from {
                to.clone_into(&mut call.call);
            }
        }
    }

    /// The receiver was moved: nothing is waited for.
    pub fn reset(&mut self) {
        self.current = None;
        self.fresh.clear();
    }

    /// Change the selection. The call being heard stays when the new selection allows it;
    /// otherwise the choice is made anew at the next block.
    pub fn select(&mut self, selection: Selection) {
        self.selection = selection;
        if self.current.as_ref().is_some_and(|c| !self.wants(&c.heard)) {
            self.current = None;
        }
    }

    /// Whether the selection allows this call (encryption aside).
    fn wants(&self, c: &Candidate) -> bool {
        !c.parties().any(|p| self.selection.blocked.contains(&p))
            && match self.selection.rule {
                Rule::Auto => true,
                Rule::Slot(slot) => c.slots.contains(&slot),
                Rule::Ssi(ssi) => c.parties().any(|p| p == ssi),
            }
    }

    fn rank(&self, c: &Candidate) -> usize {
        c.parties()
            .filter_map(|p| self.selection.preferred.iter().position(|x| *x == p))
            .min()
            .unwrap_or(usize::MAX)
    }

    /// A voice block of `candidate` arrived. True: hand it to the codec.
    pub fn offer(&mut self, candidate: Candidate, now: u64) -> bool {
        self.fresh
            .retain(|(_, _, at)| now.saturating_sub(*at) < FRESH_MS);
        match self
            .fresh
            .iter_mut()
            .find(|(c, _, _)| c.call == candidate.call)
        {
            Some(entry) => {
                entry.0 = candidate.clone();
                entry.2 = now;
            }
            None => self.fresh.push((candidate.clone(), now, now)),
        }
        let allowed = !candidate.withheld && self.wants(&candidate);
        if let Some(current) = self.current.as_mut() {
            if current.heard.call == candidate.call {
                if allowed {
                    let dst = candidate.dst.or(current.heard.dst);
                    let src = candidate.src.or(current.heard.src);
                    current.heard = candidate;
                    current.heard.dst = dst;
                    current.heard.src = src;
                    current.voice = now;
                    current.ended = None;
                    return true;
                }
                // Turned out encrypted or blocked: give it up at once.
                self.current = None;
            } else {
                // A release can be missed on the air: a call without voice for as long as an
                // ended one is waited for does not keep the others from being heard.
                let (since, wait) = match (current.ended, self.selection.rule) {
                    (ended, Rule::Auto) => (ended.unwrap_or(current.voice), HANG_MS),
                    (None, _) => (current.voice, FRESH_MS),
                    (Some(ended), _) => (ended, 0),
                };
                if now.saturating_sub(since) < wait {
                    // The next transmission of the same conversation goes on.
                    if current.ended.is_some() && allowed && follows(&candidate, &current.heard) {
                        self.take(&candidate, now);
                        return true;
                    }
                    return false;
                }
                self.current = None;
            }
        }
        let best = self
            .fresh
            .iter()
            .filter(|(c, _, _)| !c.withheld && self.wants(c))
            .min_by_key(|(c, first, _)| (self.rank(c), u8::MAX - c.priority, *first))
            .map(|(c, _, _)| c.clone());
        let Some(best) = best else {
            return false;
        };
        self.take(&best, now);
        best.call == candidate.call
    }

    fn take(&mut self, c: &Candidate, now: u64) {
        self.current = Some(Current {
            heard: c.clone(),
            voice: now,
            ended: None,
        });
    }

    /// Whether the choice changed since the last call of this (the status document is due).
    pub fn take_changed(&mut self, now: u64) -> bool {
        let state = (
            self.current.as_ref().map(|c| c.heard.call.clone()),
            self.current.as_ref().is_some_and(|c| c.ended.is_some()),
            self.holding(now),
        );
        let changed = state != self.reported;
        self.reported = state;
        changed
    }

    /// `auto` is waiting for the conversation it heard last.
    fn holding(&self, now: u64) -> bool {
        self.selection.rule == Rule::Auto
            && self
                .current
                .as_ref()
                .and_then(|c| c.ended)
                .is_some_and(|at| now.saturating_sub(at) < HANG_MS)
    }

    /// A call is over.
    pub fn ended(&mut self, call: &str, now: u64) {
        self.fresh.retain(|(c, _, _)| c.call != call);
        if let Some(current) = self.current.as_mut().filter(|c| c.heard.call == call) {
            current.ended.get_or_insert(now);
        }
    }

    /// Add `audio` to the status document and say of each call in `now` whether it is heard.
    /// `unavailable` is why nothing can be heard at all ("disabled", "no-codec").
    pub fn describe(
        &self,
        status: &mut Value,
        calls: &[Candidate],
        unavailable: Option<&str>,
        now: u64,
    ) {
        let heard = match (&self.current, unavailable) {
            (Some(current), None) if current.ended.is_none() => calls
                .iter()
                .find(|c| c.call == current.heard.call && !c.withheld && self.wants(c)),
            _ => None,
        };
        if let Some(list) = status.get_mut("now").and_then(Value::as_array_mut) {
            for entry in list {
                let Some(call) = calls
                    .iter()
                    .find(|c| entry.get("call").and_then(Value::as_str) == Some(c.call.as_str()))
                else {
                    continue;
                };
                let state = if call.withheld {
                    "withheld"
                } else if unavailable.is_some() {
                    continue;
                } else if heard.is_some_and(|h| h.call == call.call) {
                    "heard"
                } else {
                    "not-selected"
                };
                entry["audio"] = json!(state);
            }
        }
        let mut audio = Map::new();
        match self.selection.rule {
            Rule::Auto => audio.insert("mode".into(), json!("auto")),
            Rule::Slot(slot) => {
                audio.insert("selected_slot".into(), json!(slot));
                audio.insert("mode".into(), json!("slot"))
            }
            Rule::Ssi(ssi) => {
                audio.insert("selected_ssi".into(), json!(ssi));
                audio.insert("mode".into(), json!("ssi"))
            }
        };
        audio.insert("blocked".into(), json!(self.selection.blocked));
        audio.insert("preferred".into(), json!(self.selection.preferred));
        if let Some(call) = heard {
            audio.insert("call".into(), json!(call.call));
            if let [slot] = call.slots[..] {
                audio.insert("slot".into(), json!(slot));
            }
        } else {
            audio.insert(
                "silent".into(),
                json!(unavailable.unwrap_or_else(|| self.why_silent(calls, now))),
            );
        }
        status["audio"] = Value::Object(audio);
    }

    fn why_silent(&self, calls: &[Candidate], now: u64) -> &'static str {
        if self.holding(now) {
            return "hang";
        }
        if calls.is_empty() {
            return "no-call";
        }
        if calls.iter().any(|c| !c.withheld && self.wants(c)) {
            return "no-voice";
        }
        if calls.iter().any(|c| c.withheld && self.wants(c)) {
            return "encrypted";
        }
        if matches!(self.selection.rule, Rule::Slot(_)) && calls.iter().any(|c| c.slots.is_empty())
        {
            return "slot-unknown";
        }
        "not-selected"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, dst: u32, src: u32) -> Candidate {
        Candidate {
            call: id.to_owned(),
            dst: Some(dst),
            src: Some(src),
            ..Candidate::default()
        }
    }

    fn selector(json: Value) -> Selector {
        Selector::new(Selection::from_json(&json).expect("selection"))
    }

    fn audio(s: &Selector, calls: &[Candidate], now: u64) -> Value {
        let mut status =
            json!({"now": calls.iter().map(|c| json!({"call": c.call})).collect::<Vec<_>>()});
        s.describe(&mut status, calls, None, now);
        status
    }

    #[test]
    fn the_first_call_is_kept_and_others_wait_for_its_end_and_the_hang_time() {
        let mut s = Selector::default();
        let (a, b) = (call("a", 9001, 1), call("b", 9002, 2));
        assert!(s.offer(a.clone(), 0));
        assert!(!s.offer(b.clone(), 10));
        assert!(s.offer(a.clone(), 60));
        let doc = audio(&s, &[a.clone(), b.clone()], 70);
        assert_eq!(doc["audio"]["call"], "a");
        assert_eq!(doc["now"][0]["audio"], "heard");
        assert_eq!(doc["now"][1]["audio"], "not-selected");
        s.ended("a", 100);
        assert!(!s.offer(b.clone(), 200));
        assert_eq!(
            audio(&s, std::slice::from_ref(&b), 200)["audio"]["silent"],
            "hang"
        );
        // A follow-up to the same group goes on during the hang time.
        assert!(s.offer(call("a2", 9001, 3), 300));
        s.ended("a2", 400);
        assert!(!s.offer(b.clone(), 400 + HANG_MS - 1));
        assert!(s.offer(b, 400 + HANG_MS));
    }

    #[test]
    fn a_call_whose_release_was_missed_does_not_keep_the_others_from_being_heard() {
        let (a, b) = (call("a", 9001, 1), call("b", 9002, 2));
        let mut s = Selector::default();
        assert!(s.offer(a.clone(), 0));
        assert!(s.offer(a.clone(), 1_000));
        // A pause within the call: it is still waited for.
        assert!(!s.offer(b.clone(), 1_000 + HANG_MS - 1));
        assert!(s.offer(a.clone(), 1_000 + HANG_MS - 1));
        let quiet = 1_000 + 2 * HANG_MS;
        assert!(s.offer(b.clone(), quiet));
        // It is the kept one now, even when the first speaks again.
        assert!(!s.offer(a, quiet + 10));

        // On a held slot the next call takes over without the hang time.
        let on = |c: Candidate| Candidate {
            slots: vec![3],
            ..c
        };
        let mut s = selector(json!({"mode": "slot", "slot": 3}));
        assert!(s.offer(on(call("a", 9001, 1)), 0));
        assert!(!s.offer(on(b.clone()), FRESH_MS - 1));
        assert!(s.offer(on(b), FRESH_MS));
    }

    #[test]
    fn the_next_call_is_chosen_by_preference_then_priority() {
        let mut high = call("high", 9002, 2);
        high.priority = 12;
        let low = call("low", 9001, 1);
        for (json, expected) in [
            (json!({"mode": "auto"}), "high"),
            (json!({"mode": "auto", "preferred": [9001]}), "low"),
        ] {
            let mut s = selector(json);
            let mut busy = call("busy", 9003, 3);
            busy.priority = 15;
            assert!(s.offer(busy, 0));
            assert!(!s.offer(low.clone(), 10));
            assert!(!s.offer(high.clone(), 20));
            s.ended("busy", 30);
            let now = 30 + HANG_MS;
            s.offer(low.clone(), now - 20);
            s.offer(high.clone(), now - 10);
            let got = s.offer(low.clone(), now);
            assert_eq!(got, expected == "low");
            assert_eq!(s.offer(high.clone(), now + 1), expected == "high");
        }
    }

    #[test]
    fn a_fixed_slot_hears_only_its_slot_and_never_guesses() {
        let mut s = selector(json!({"mode": "slot", "slot": 3}));
        let mut a = call("a", 9001, 1);
        let mut b = call("b", 9002, 2);
        assert!(!s.offer(a.clone(), 0));
        assert_eq!(
            audio(&s, std::slice::from_ref(&a), 0)["audio"]["silent"],
            "slot-unknown"
        );
        a.slots = vec![2];
        b.slots = vec![3];
        assert!(!s.offer(a.clone(), 10));
        assert!(s.offer(b.clone(), 20));
        let doc = audio(&s, &[a.clone(), b.clone()], 30);
        assert_eq!(doc["audio"]["slot"], 3);
        assert_eq!(doc["audio"]["selected_slot"], 3);
        // No hang time: the next call on the slot is heard at once.
        s.ended("b", 40);
        let mut c = call("c", 9004, 4);
        c.slots = vec![3];
        assert!(s.offer(c, 50));
    }

    #[test]
    fn a_fixed_ssi_matches_group_or_subscriber() {
        for ssi in [9002, 2] {
            let mut s = selector(json!({"mode": "ssi", "ssi": ssi}));
            assert!(!s.offer(call("a", 9001, 1), 0));
            assert!(s.offer(call("b", 9002, 2), 10));
        }
        let mut s = selector(json!({"mode": "ssi", "ssi": 7}));
        let a = call("a", 9001, 1);
        assert!(!s.offer(a.clone(), 0));
        assert_eq!(audio(&s, &[a], 0)["audio"]["silent"], "not-selected");
    }

    #[test]
    fn blocked_groups_and_talkers_are_not_heard() {
        let mut s = selector(json!({"mode": "auto", "blocked": [9001, 5]}));
        assert!(!s.offer(call("a", 9001, 1), 0));
        let mut b = call("b", 9002, 2);
        assert!(s.offer(b.clone(), 10));
        // A blocked subscriber starts talking in the heard call.
        b.talker = Some(5);
        assert!(!s.offer(b, 20));
    }

    #[test]
    fn encrypted_calls_are_withheld_and_do_not_hold_the_choice() {
        let mut s = Selector::default();
        let mut secret = call("e", 9001, 1);
        secret.withheld = true;
        assert!(!s.offer(secret.clone(), 0));
        let doc = audio(&s, std::slice::from_ref(&secret), 0);
        assert_eq!(doc["audio"]["silent"], "encrypted");
        assert_eq!(doc["now"][0]["audio"], "withheld");
        assert!(s.offer(call("b", 9002, 2), 10));
    }

    #[test]
    fn a_new_selection_takes_effect_at_the_next_block() {
        let mut s = Selector::default();
        let (a, b) = (call("a", 9001, 1), call("b", 9002, 2));
        assert!(s.offer(a.clone(), 0));
        s.select(Selection {
            rule: Rule::Ssi(9002),
            ..Selection::default()
        });
        assert!(!s.offer(a, 10));
        assert!(s.offer(b, 20));
    }

    #[test]
    fn the_answer_of_an_individual_call_goes_on_during_the_hang_time() {
        let mut s = Selector::default();
        assert!(s.offer(call("a", 200, 100), 0));
        s.ended("a", 100);
        assert!(!s.offer(call("other", 9001, 3), 200));
        assert!(!s.offer(call("third", 100, 300), 200));
        assert!(s.offer(call("answer", 100, 200), 300));
    }

    #[test]
    fn a_new_selection_keeps_the_heard_call_while_it_is_allowed() {
        let mut s = Selector::default();
        let (a, b) = (call("a", 9001, 1), call("b", 9002, 2));
        assert!(!s.offer(
            Candidate {
                withheld: true,
                ..b.clone()
            },
            0
        ));
        assert!(s.offer(a.clone(), 10));
        s.select(Selection {
            blocked: vec![77],
            preferred: vec![9002],
            ..Selection::default()
        });
        assert!(!s.offer(b.clone(), 20));
        assert!(s.offer(a.clone(), 30));
        s.select(Selection {
            blocked: vec![9001],
            ..Selection::default()
        });
        assert!(!s.offer(a, 40));
        assert!(s.offer(b, 50));
    }

    #[test]
    fn integral_floats_are_integers() {
        let s = Selection::from_json(&json!({"mode": "slot", "slot": 2.0, "blocked": [9001.0]}))
            .expect("valid");
        assert_eq!((s.rule, s.blocked), (Rule::Slot(2), vec![9001]));
        assert!(Selection::from_json(&json!({"mode": "slot", "slot": 2.5})).is_err());
    }

    #[test]
    fn bad_selections_are_refused() {
        for bad in [
            json!(null),
            json!({}),
            json!({"mode": "slot"}),
            json!({"mode": "slot", "slot": 5}),
            json!({"mode": "ssi", "ssi": 0}),
            json!({"mode": "auto", "slot": 1}),
            json!({"mode": "auto", "blocked": [0]}),
            json!({"mode": "auto", "blocked": vec![1; MAX_LIST + 1]}),
            json!({"mode": "auto", "extra": 1}),
        ] {
            assert!(Selection::from_json(&bad).is_err(), "{bad}");
        }
    }
}
