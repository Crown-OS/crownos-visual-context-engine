//! Procedure mining (docs/09 §24.4): closed sequential patterns over action sequences, found
//! with PrefixSpan under gap constraints, and closure checks in the style of BIDE+.

mod closure;
mod encoding;
mod prefix_span;

use context_core::{Action, Micros, TimedAction};
use serde::{Deserialize, Serialize};

use crate::util::narrow::to_f32;

/// A routine that the user does again and again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Procedure {
    pub steps: Vec<Action>,
    /// The number of sequences that contain the steps in order.
    pub support: u32,
    pub distinct_days: u32,
    /// Item `i` is `support(steps[..=i + 1]) / support(steps[..=i])`: the confidence that
    /// step `i + 1` comes after the first `i + 1` steps.
    pub next_step_confidence: Vec<f32>,
}

/// The defaults are the values of docs/09 §24.4.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MiningConfig {
    /// The lowest support, whatever the number of sequences.
    pub min_support: usize,
    /// The support must also be at least this percentage of the sequences.
    pub min_support_percent: usize,
    pub min_distinct_days: usize,
    /// The most actions between two steps of a pattern.
    pub max_gap_actions: usize,
    /// The most time between two steps of a pattern. Both gap limits apply.
    pub max_gap_time: Micros,
    pub max_len: usize,
    /// Local time minus UTC, for the day of each sequence.
    pub utc_offset: Micros,
}

impl Default for MiningConfig {
    fn default() -> Self {
        Self {
            min_support: 3,
            min_support_percent: 1,
            min_distinct_days: 2,
            max_gap_actions: 3,
            max_gap_time: Micros::from_secs(5 * 60),
            max_len: 6,
            utc_offset: Micros::ZERO,
        }
    }
}

impl MiningConfig {
    fn support_threshold(&self, sequence_count: usize) -> usize {
        let share = (sequence_count * self.min_support_percent).div_ceil(100);
        self.min_support.max(share).max(1)
    }
}

/// Mines the closed procedures of `sequences` (episodes, or 30-minute windows), most
/// supported first. Repeats in a sequence collapse into one action. A pattern needs at least
/// two steps and at least one step that is not context-only.
pub fn mine_procedures(sequences: &[Vec<TimedAction>], config: &MiningConfig) -> Vec<Procedure> {
    let encoded = encoding::encode(sequences, config.utc_offset);
    let constraints = prefix_span::Constraints {
        min_support: config.support_threshold(encoded.sequences.len()),
        min_distinct_days: config.min_distinct_days,
        max_gap_actions: config.max_gap_actions,
        max_gap_seconds: config.max_gap_time.as_secs(),
        max_len: config.max_len,
    };
    let patterns = prefix_span::frequent_patterns(&encoded.sequences, &constraints);
    let mut closed: Vec<&[u32]> = closure::closed_patterns(&patterns)
        .into_iter()
        .filter(|pattern| pattern.len() >= 2)
        .filter(|pattern| !pattern.iter().all(|item| encoded.is_context_only(*item)))
        .collect();
    let support_of = |pattern: &[u32]| patterns.get(pattern).map_or(0, |stats| stats.support);
    closed.sort_unstable_by(|left, right| {
        support_of(right)
            .cmp(&support_of(left))
            .then(right.len().cmp(&left.len()))
            .then(left.cmp(right))
    });
    closed
        .into_iter()
        .filter_map(|pattern| {
            let stats = patterns.get(pattern)?;
            let next_step_confidence = (1..pattern.len())
                .map(|length| {
                    let before = support_of(pattern.get(..length)?);
                    let after = support_of(pattern.get(..=length)?);
                    Some(to_f32(f64::from(after) / f64::from(before.max(1))))
                })
                .collect::<Option<Vec<f32>>>()?;
            Some(Procedure {
                steps: pattern
                    .iter()
                    .map(|item| encoded.action(*item).cloned())
                    .collect::<Option<Vec<Action>>>()?,
                support: stats.support,
                distinct_days: stats.distinct_days,
                next_step_confidence,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
