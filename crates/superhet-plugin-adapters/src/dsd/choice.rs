//! Which timeslot is heard: `auto`, one slot or one radio or talkgroup as TETRA has it (the same
//! selector), or both slots mixed (`docs/plugins-dsd.md`, "Which slot you hear").

use serde_json::{Value, json};

use crate::tetra::voice::{Candidate, Rule, Selection, Selector};

pub struct Choice {
    both: bool,
    selector: Selector,
}

/// A parsed `voice` member.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    pub both: bool,
    pub selection: Selection,
}

impl Wish {
    /// `{"mode": "auto" | "slot" | "ssi" | "both", "slot"?, "ssi"?, "blocked"?, "preferred"?}`.
    ///
    /// # Errors
    /// As [`Selection::from_json`]; DMR has the slots 1 and 2.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let both = value["mode"] == "both";
        let mut value = value.clone();
        if both {
            value["mode"] = json!("auto");
        }
        let selection = Selection::from_json(&value)?;
        if matches!(selection.rule, Rule::Slot(slot) if slot > 2) {
            return Err("voice.slot must be 1 or 2".to_owned());
        }
        Ok(Self { both, selection })
    }
}

impl Choice {
    #[must_use]
    pub fn new(wish: Wish) -> Self {
        Self {
            both: wish.both,
            selector: Selector::new(wish.selection),
        }
    }

    pub fn select(&mut self, wish: Wish) {
        self.both = wish.both;
        self.selector.select(wish.selection);
    }

    pub fn reset(&mut self) {
        self.selector.reset();
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        self.selector.rename(from, to);
    }

    pub fn ended(&mut self, call: &str, now: u64) {
        self.selector.ended(call, now);
    }

    pub fn take_changed(&mut self, now: u64) -> bool {
        self.selector.take_changed(now)
    }

    fn blocked(&self, c: &Candidate) -> bool {
        let blocked = &self.selector.selection().blocked;
        [c.dst, c.src].iter().flatten().any(|p| blocked.contains(p))
    }

    /// A block of voice of `candidate` arrived; true when it is to be played.
    pub fn offer(&mut self, candidate: Candidate, now: u64) -> bool {
        if self.both {
            return !candidate.withheld && !self.blocked(&candidate);
        }
        self.selector.take_over(&candidate, now);
        self.selector.offer(candidate, now)
    }

    /// Add `audio` to the status document and say of each call in `now` whether it is heard.
    pub fn describe(
        &self,
        status: &mut Value,
        calls: &[Candidate],
        unavailable: Option<&str>,
        now: u64,
    ) {
        self.selector.describe(status, calls, unavailable, now);
        if !self.both {
            return;
        }
        let heard: Vec<&Candidate> = calls
            .iter()
            .filter(|c| unavailable.is_none() && !c.withheld && !self.blocked(c))
            .collect();
        if let Some(list) = status.get_mut("now").and_then(Value::as_array_mut) {
            for entry in list {
                let Some(call) = calls.iter().find(|c| entry["call"] == c.call.as_str()) else {
                    continue;
                };
                if call.withheld {
                    entry["audio"] = json!("withheld");
                } else if unavailable.is_none() {
                    let is_heard = heard.iter().any(|h| h.call == call.call);
                    entry["audio"] = json!(if is_heard { "heard" } else { "not-selected" });
                }
            }
        }
        let mut audio = json!({
            "mode": "both",
            "blocked": self.selector.selection().blocked,
            "preferred": self.selector.selection().preferred,
        });
        if let Some(first) = heard.first() {
            audio["call"] = json!(first.call);
            if let [slot] = first.slots[..] {
                audio["slot"] = json!(slot);
            }
            audio["calls"] = json!(heard.iter().map(|c| &c.call).collect::<Vec<_>>());
        } else {
            audio["silent"] = json!(unavailable.unwrap_or_else(|| {
                if calls.is_empty() {
                    "no-call"
                } else if calls.iter().any(|c| c.withheld && !self.blocked(c)) {
                    "encrypted"
                } else {
                    "not-selected"
                }
            }));
        }
        status["audio"] = audio;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, slot: u8, dst: u32) -> Candidate {
        Candidate {
            call: id.to_owned(),
            dst: Some(dst),
            slots: vec![slot],
            ..Candidate::default()
        }
    }

    fn choice(json: Value) -> Choice {
        Choice::new(Wish::from_json(&json).expect("wish"))
    }

    #[test]
    fn auto_keeps_one_slot_and_both_takes_all_but_the_blocked() {
        let (a, b) = (call("a", 1, 9001), call("b", 2, 9002));
        let mut auto = choice(json!({"mode": "auto"}));
        assert!(auto.offer(a.clone(), 0));
        assert!(!auto.offer(b.clone(), 1));
        let mut two = choice(json!({"mode": "slot", "slot": 2}));
        assert!(!two.offer(a.clone(), 0));
        assert!(two.offer(b.clone(), 1));
        let mut both = choice(json!({"mode": "both", "blocked": [9002]}));
        assert!(both.offer(a.clone(), 0));
        assert!(!both.offer(b.clone(), 1));
        let mut doc = json!({"now": [{"call": "a"}, {"call": "b"}]});
        both.describe(&mut doc, &[a, b], None, 2);
        assert_eq!(doc["audio"]["mode"], "both");
        assert_eq!(doc["audio"]["calls"], json!(["a"]));
        assert_eq!(doc["now"][1]["audio"], "not-selected");
    }

    #[test]
    fn the_hang_time_holds_back_the_other_slot_only() {
        let mut auto = choice(json!({"mode": "auto"}));
        assert!(auto.offer(call("group", 1, 9001), 0));
        auto.ended("group", 100);
        assert!(!auto.offer(call("other", 2, 9002), 200));
        assert!(auto.offer(call("private", 1, 7), 1_500));
        let mut blocked = choice(json!({"mode": "auto", "blocked": [7]}));
        assert!(blocked.offer(call("group", 1, 9001), 0));
        blocked.ended("group", 100);
        assert!(!blocked.offer(call("private", 1, 7), 1_500));
    }

    #[test]
    fn slots_three_and_four_are_tetra_only() {
        assert!(Wish::from_json(&json!({"mode": "slot", "slot": 3})).is_err());
        assert!(Wish::from_json(&json!({"mode": "both", "slot": 1})).is_err());
    }
}
