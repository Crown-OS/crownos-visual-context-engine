//! The three baselines of docs/09 §24.5. Each gives a distribution over the symbols it saw,
//! without the last action. The scorer mixes in ε uniform, as `ppm-mix` does.

use std::collections::HashMap;

use context_core::{ActionSymbol, Vocabulary};

use crate::predictor::Score;

const UNIFORM_WEIGHT: f32 = 1e-3;

pub(crate) trait Baseline {
    /// Probabilities that sum to 1, or nothing when the baseline knows nothing yet.
    fn distribution(&self, previous: Option<u16>) -> Vec<(u16, f32)>;
    fn learn(&mut self, previous: Option<u16>, symbol: u16);
}

fn normalised(mut weights: Vec<(u16, f32)>, previous: Option<u16>) -> Vec<(u16, f32)> {
    weights.retain(|(symbol, weight)| Some(*symbol) != previous && *weight > 0.0);
    let total: f32 = weights.iter().map(|(_, weight)| weight).sum();
    for (_, weight) in &mut weights {
        *weight /= total;
    }
    weights
}

/// Ranks actions by how recently they happened.
#[derive(Debug, Default)]
pub(crate) struct MostRecent {
    newest_first: Vec<u16>,
}

impl Baseline for MostRecent {
    fn distribution(&self, previous: Option<u16>) -> Vec<(u16, f32)> {
        let mut weight = 1.0;
        let weights = self
            .newest_first
            .iter()
            .filter(|symbol| Some(**symbol) != previous)
            .map(|symbol| {
                weight *= 0.5;
                (*symbol, weight)
            })
            .collect();
        normalised(weights, previous)
    }

    fn learn(&mut self, _previous: Option<u16>, symbol: u16) {
        self.newest_first.retain(|stored| *stored != symbol);
        self.newest_first.insert(0, symbol);
    }
}

#[derive(Debug, Default)]
pub(crate) struct MostFrequent {
    counts: HashMap<u16, f32>,
}

impl Baseline for MostFrequent {
    fn distribution(&self, previous: Option<u16>) -> Vec<(u16, f32)> {
        normalised(
            self.counts
                .iter()
                .map(|(symbol, count)| (*symbol, *count))
                .collect(),
            previous,
        )
    }

    fn learn(&mut self, _previous: Option<u16>, symbol: u16) {
        *self.counts.entry(symbol).or_default() += 1.0;
    }
}

/// Order-1 Markov counts. With no counts after the last action it falls back to frequency.
#[derive(Debug, Default)]
pub(crate) struct Markov {
    transitions: HashMap<u16, HashMap<u16, f32>>,
    fallback: MostFrequent,
}

impl Baseline for Markov {
    fn distribution(&self, previous: Option<u16>) -> Vec<(u16, f32)> {
        let row = previous.and_then(|previous| self.transitions.get(&previous));
        match row {
            Some(row) => normalised(
                row.iter()
                    .map(|(symbol, count)| (*symbol, *count))
                    .collect(),
                previous,
            ),
            None => self.fallback.distribution(previous),
        }
    }

    fn learn(&mut self, previous: Option<u16>, symbol: u16) {
        if let Some(previous) = previous {
            *self
                .transitions
                .entry(previous)
                .or_default()
                .entry(symbol)
                .or_default() += 1.0;
        }
        self.fallback.learn(previous, symbol);
    }
}

/// `symbol_slots` is the number of known symbols before `observed`, plus one for a new one.
pub(crate) fn score(
    baseline: &dyn Baseline,
    previous: Option<u16>,
    observed: u16,
    symbol_slots: usize,
    vocabulary: &Vocabulary,
) -> Score {
    let symbol_count = symbol_slots
        .saturating_sub(usize::from(previous.is_some()))
        .max(1);
    let uniform = 1.0 / symbol_count as f32;
    let mut distribution = baseline.distribution(previous);
    if distribution.is_empty() {
        return Score {
            probability: uniform,
            rank: None,
            top_probability: None,
        };
    }
    let smoothed =
        |probability: f32| (1.0 - UNIFORM_WEIGHT) * probability + UNIFORM_WEIGHT * uniform;
    let probability = distribution
        .iter()
        .find(|(symbol, _)| *symbol == observed)
        .map_or(smoothed(0.0), |(_, probability)| smoothed(*probability));
    distribution.retain(|(symbol, _)| {
        vocabulary
            .action(ActionSymbol(*symbol))
            .is_some_and(|action| !action.is_context_only())
    });
    distribution
        .sort_unstable_by(|left, right| right.1.total_cmp(&left.1).then(left.0.cmp(&right.0)));
    Score {
        probability,
        rank: distribution
            .iter()
            .position(|(symbol, _)| *symbol == observed),
        top_probability: distribution
            .first()
            .map(|(_, probability)| smoothed(*probability)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn most_recent_ranks_by_recency_without_the_last_action() {
        let mut baseline = MostRecent::default();
        for symbol in [1, 2, 3] {
            baseline.learn(None, symbol);
        }
        let ranked: Vec<u16> = baseline
            .distribution(Some(3))
            .iter()
            .map(|(s, _)| *s)
            .collect();
        assert_eq!(ranked, [2, 1]);
    }

    #[test]
    fn markov_uses_the_row_of_the_last_action() {
        let mut baseline = Markov::default();
        for (previous, symbol) in [
            (None, 1),
            (Some(1), 2),
            (Some(2), 1),
            (Some(1), 2),
            (Some(2), 3),
        ] {
            baseline.learn(previous, symbol);
        }
        let row = baseline.distribution(Some(1));
        assert_eq!(row, [(2, 1.0)]);
        let fallback = baseline.distribution(Some(3));
        assert_eq!(fallback.len(), 2);
    }
}
