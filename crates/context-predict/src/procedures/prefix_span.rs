//! PrefixSpan (Pei et al., ICDE 2001) with gap constraints. A projection keeps every end
//! position of the prefix in a sequence, not only the first, because with a gap limit a
//! later end can allow an extension that the first end does not.

use std::collections::HashMap;

use crate::procedures::encoding::EncodedSequence;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Constraints {
    pub(crate) min_support: usize,
    pub(crate) min_distinct_days: usize,
    pub(crate) max_gap_actions: usize,
    pub(crate) max_gap_seconds: i64,
    pub(crate) max_len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PatternStats {
    pub(crate) support: u32,
    pub(crate) distinct_days: u32,
}

pub(crate) type Patterns = HashMap<Vec<u32>, PatternStats>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Projection {
    sequence: usize,
    ends: Vec<usize>,
}

/// Each frequent pattern with its stats. All prefixes of a frequent pattern are in the map.
pub(crate) fn frequent_patterns(
    sequences: &[EncodedSequence],
    constraints: &Constraints,
) -> Patterns {
    let mut patterns = Patterns::new();
    if constraints.max_len == 0 {
        return patterns;
    }
    let mut single_items: HashMap<u32, Vec<Projection>> = HashMap::new();
    for (sequence_index, sequence) in sequences.iter().enumerate() {
        for (position, item) in sequence.items.iter().enumerate() {
            push_end(
                single_items.entry(*item).or_default(),
                sequence_index,
                position,
            );
        }
    }
    let mut pattern = Vec::with_capacity(constraints.max_len);
    for (item, projections) in single_items {
        pattern.push(item);
        grow(
            &mut pattern,
            &projections,
            sequences,
            constraints,
            &mut patterns,
        );
        pattern.pop();
    }
    patterns
}

fn push_end(projections: &mut Vec<Projection>, sequence: usize, end: usize) {
    match projections.last_mut() {
        Some(projection) if projection.sequence == sequence => projection.ends.push(end),
        _ => projections.push(Projection {
            sequence,
            ends: vec![end],
        }),
    }
}

fn stats(projections: &[Projection], sequences: &[EncodedSequence]) -> PatternStats {
    let mut days: Vec<i64> = projections
        .iter()
        .filter_map(|projection| {
            sequences
                .get(projection.sequence)
                .map(|sequence| sequence.day)
        })
        .collect();
    days.sort_unstable();
    days.dedup();
    PatternStats {
        support: u32::try_from(projections.len()).unwrap_or(u32::MAX),
        distinct_days: u32::try_from(days.len()).unwrap_or(u32::MAX),
    }
}

fn grow(
    pattern: &mut Vec<u32>,
    projections: &[Projection],
    sequences: &[EncodedSequence],
    constraints: &Constraints,
    patterns: &mut Patterns,
) {
    let pattern_stats = stats(projections, sequences);
    let frequent = pattern_stats.support as usize >= constraints.min_support
        && pattern_stats.distinct_days as usize >= constraints.min_distinct_days;
    if !frequent {
        return;
    }
    patterns.insert(pattern.clone(), pattern_stats);
    if pattern.len() >= constraints.max_len {
        return;
    }
    let mut extensions: HashMap<u32, Vec<Projection>> = HashMap::new();
    for projection in projections {
        let Some(sequence) = sequences.get(projection.sequence) else {
            continue;
        };
        for &end in &projection.ends {
            let Some(&end_second) = sequence.seconds.get(end) else {
                continue;
            };
            let reach =
                (end + 1 + constraints.max_gap_actions).min(sequence.items.len().saturating_sub(1));
            for position in end + 1..=reach {
                let (Some(&item), Some(&second)) =
                    (sequence.items.get(position), sequence.seconds.get(position))
                else {
                    break;
                };
                if second - end_second > constraints.max_gap_seconds {
                    break;
                }
                push_end(
                    extensions.entry(item).or_default(),
                    projection.sequence,
                    position,
                );
            }
        }
    }
    for (item, mut extension) in extensions {
        for projection in &mut extension {
            projection.ends.sort_unstable();
            projection.ends.dedup();
        }
        pattern.push(item);
        grow(pattern, &extension, sequences, constraints, patterns);
        pattern.pop();
    }
}
