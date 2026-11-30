use std::collections::VecDeque;

use context_core::{ActionSymbol, ProjectId};

use crate::util::calendar::DayPart;
use crate::util::context_hash::{mix, suffix_keys};
use crate::util::prehashed::PrehashedSet;

/// E1 uses orders 0 to 3.
pub(crate) const SEQUENCE_ORDERS: usize = 4;
/// E5 matches procedure prefixes of up to this many actions: `max_len` 6 minus the next step.
pub(crate) const PROCEDURE_PREFIX_LIMIT: usize = 5;
pub(crate) const TIME_OF_DAY_CONTEXTS: usize = crate::util::calendar::HOUR_BUCKETS * 2 * 2;

const SEQUENCE_SALT: u64 = 0x51E7_C0DE_0000_00E1;
const PROJECT_SALT: u64 = 0x51E7_C0DE_0000_00E2;
const PROCEDURE_SALT: u64 = 0x51E7_C0DE_0000_00E5;
const NO_PROJECT: u64 = u64::MAX;
const NO_SYMBOL: u64 = u64::MAX;

/// The contexts that one observation or prediction reads and updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContextKeys {
    /// Item `n` is the key of order `n`. It is `None` when the history is shorter than `n`.
    pub(crate) sequence: [Option<u64>; SEQUENCE_ORDERS],
    pub(crate) project: u64,
    pub(crate) time_of_day: usize,
    /// The longest procedure prefix that the newest actions match.
    pub(crate) procedure: Option<u64>,
    pub(crate) last: Option<ActionSymbol>,
}

impl ContextKeys {
    pub(crate) fn new(
        history: &VecDeque<ActionSymbol>,
        project: Option<ProjectId>,
        day_part: DayPart,
        session_start: bool,
        procedure_prefixes: &PrehashedSet,
    ) -> Self {
        let mut sequence = [None; SEQUENCE_ORDERS];
        let higher_orders = suffix_keys(SEQUENCE_SALT, history.iter().rev());
        for (slot, key) in sequence
            .iter_mut()
            .zip(std::iter::once(SEQUENCE_SALT).chain(higher_orders))
        {
            *slot = Some(key);
        }
        let last = history.back().copied();
        let project_key = mix(
            mix(
                PROJECT_SALT,
                project.map_or(NO_PROJECT, |project| project.0),
            ),
            last.map_or(NO_SYMBOL, |symbol| u64::from(symbol.0)),
        );
        let procedure = if procedure_prefixes.is_empty() {
            None
        } else {
            suffix_keys(PROCEDURE_SALT, history.iter().rev())
                .take(PROCEDURE_PREFIX_LIMIT)
                .filter(|key| procedure_prefixes.contains(key))
                .last()
        };
        Self {
            sequence,
            project: project_key,
            time_of_day: (day_part.hour_bucket * 2 + usize::from(day_part.weekend)) * 2
                + usize::from(session_start),
            procedure,
            last,
        }
    }
}

/// The order-1 E1 context after `symbol`, where the successor priors go.
pub(crate) fn sequence_key_after(symbol: ActionSymbol) -> u64 {
    mix(SEQUENCE_SALT, u64::from(symbol.0))
}

/// The E5 context of a procedure prefix, in the same form as the history keys.
pub(crate) fn procedure_key(prefix: &[ActionSymbol]) -> Option<u64> {
    suffix_keys(PROCEDURE_SALT, prefix.iter().rev()).last()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(symbols: &[u16]) -> VecDeque<ActionSymbol> {
        symbols.iter().copied().map(ActionSymbol).collect()
    }

    const MORNING: DayPart = DayPart {
        hour_bucket: 2,
        weekend: false,
    };

    #[test]
    fn sequence_keys_exist_up_to_the_history_length() {
        let none = PrehashedSet::default();
        let keys = ContextKeys::new(&history(&[4, 5]), None, MORNING, false, &none);
        assert!(keys.sequence[0].is_some() && keys.sequence[2].is_some());
        assert!(keys.sequence[3].is_none());
        assert_eq!(keys.sequence[1], Some(sequence_key_after(ActionSymbol(5))));
        assert_eq!(keys.last, Some(ActionSymbol(5)));
    }

    #[test]
    fn the_longest_procedure_prefix_is_found() {
        let mut prefixes = PrehashedSet::default();
        for prefix in [&[7u16][..], &[6, 7], &[1, 2]] {
            let symbols: Vec<ActionSymbol> = prefix.iter().copied().map(ActionSymbol).collect();
            prefixes.extend(procedure_key(&symbols));
        }
        let keys = ContextKeys::new(&history(&[3, 6, 7]), None, MORNING, false, &prefixes);
        assert_eq!(
            keys.procedure,
            procedure_key(&[ActionSymbol(6), ActionSymbol(7)])
        );
    }

    #[test]
    fn time_of_day_contexts_are_distinct() {
        let none = PrehashedSet::default();
        let mut seen = std::collections::HashSet::new();
        for hour_bucket in 0..crate::util::calendar::HOUR_BUCKETS {
            for weekend in [false, true] {
                for session_start in [false, true] {
                    let part = DayPart {
                        hour_bucket,
                        weekend,
                    };
                    let keys = ContextKeys::new(&history(&[]), None, part, session_start, &none);
                    assert!(keys.time_of_day < TIME_OF_DAY_CONTEXTS);
                    seen.insert(keys.time_of_day);
                }
            }
        }
        assert_eq!(seen.len(), TIME_OF_DAY_CONTEXTS);
    }
}
