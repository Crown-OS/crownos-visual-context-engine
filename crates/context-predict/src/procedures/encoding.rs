use std::collections::HashMap;

use context_core::{Action, Micros, TimedAction};

use crate::util::calendar::local_day;

/// One sequence as dense item ids, with the second of each item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EncodedSequence {
    pub(crate) items: Vec<u32>,
    pub(crate) seconds: Vec<i64>,
    pub(crate) day: i64,
}

#[derive(Debug)]
pub(crate) struct Encoding<'a> {
    actions: Vec<&'a Action>,
    pub(crate) sequences: Vec<EncodedSequence>,
}

impl Encoding<'_> {
    pub(crate) fn action(&self, item: u32) -> Option<&Action> {
        self.actions.get(item as usize).copied()
    }

    pub(crate) fn is_context_only(&self, item: u32) -> bool {
        self.action(item).is_some_and(Action::is_context_only)
    }
}

/// Gives each distinct action an id and collapses repeats.
pub(crate) fn encode(sequences: &[Vec<TimedAction>], utc_offset: Micros) -> Encoding<'_> {
    let mut ids: HashMap<&Action, u32> = HashMap::new();
    let mut actions = Vec::new();
    let mut encoded = Vec::with_capacity(sequences.len());
    for sequence in sequences {
        let Some(first) = sequence.first() else {
            continue;
        };
        let mut items = Vec::with_capacity(sequence.len());
        let mut seconds = Vec::with_capacity(sequence.len());
        for timed in sequence {
            let next_id = u32::try_from(actions.len()).unwrap_or(u32::MAX);
            let item = *ids.entry(timed.action()).or_insert_with(|| {
                actions.push(timed.action());
                next_id
            });
            if items.last() != Some(&item) {
                items.push(item);
                seconds.push(timed.at().0.div_euclid(1_000_000));
            }
        }
        encoded.push(EncodedSequence {
            items,
            seconds,
            day: local_day(first.at(), utc_offset),
        });
    }
    Encoding {
        actions,
        sequences: encoded,
    }
}
