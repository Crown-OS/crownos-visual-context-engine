//! One `ppm-mix` distribution. Each count expert backs off to uniform over all known symbols
//! plus one slot for a new action. Repeats collapse, so the next action is never the last
//! one: each expert is conditioned on "not the last action" before the experts are mixed.

use context_core::Micros;

use crate::calibration::DistributionSummary;
use crate::mixing::{FixedShare, LEARNED_EXPERTS};
use crate::prediction::Expert;
use crate::predictor::Predictor;
use crate::predictor::candidates::{CandidateSet, MassSink, NO_SYMBOL, Parts, TargetMasses};
use crate::predictor::keys::ContextKeys;

const SEQUENCE: usize = 0;
const PROJECT: usize = 1;
const TIME_OF_DAY: usize = 2;
const RECENCY: usize = 3;
const PROCEDURE: usize = 4;
/// E1 orders from this one up get [`crate::PredictorConfig::long_context_escape_prior`].
const LONG_CONTEXT_ORDER: usize = 2;
/// An expert that gives nearly all its mass to the last action is replaced by uniform.
const DEGENERATE_REMAINDER: f32 = 1e-6;

/// `p_e(x) = parts[e] · scale[e] + floor[e]` for each learned expert `e`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ExpertForm {
    scale: Parts,
    floor: Parts,
    symbol_count: usize,
}

impl ExpertForm {
    fn probability(&self, expert: usize, parts: Option<&Parts>) -> f32 {
        let part = parts
            .and_then(|parts| parts.get(expert))
            .copied()
            .unwrap_or(0.0);
        let scale = self.scale.get(expert).copied().unwrap_or(0.0);
        let floor = self.floor.get(expert).copied().unwrap_or(0.0);
        part * scale + floor
    }

    fn likelihoods(&self, parts: Option<&Parts>) -> Parts {
        std::array::from_fn(|expert| self.probability(expert, parts))
    }
}

impl Predictor {
    /// Lets every expert write its mass into `sink`, then conditions each expert on "not the
    /// last action".
    fn collect(&self, keys: &ContextKeys, active: Micros, sink: &mut impl MassSink) -> ExpertForm {
        let symbol_slots = self.vocabulary.len() + 1;
        let uniform_over_slots = 1.0 / symbol_slots as f32;
        let long_context_prior =
            self.config.long_context_escape_prior * self.sequence_decay.increment(active);

        let mut carry = 1.0;
        for (order, key) in keys.sequence.iter().enumerate().rev() {
            let Some(key) = key else {
                continue;
            };
            let prior = if order >= LONG_CONTEXT_ORDER {
                long_context_prior
            } else {
                0.0
            };
            carry = sink.add_context(SEQUENCE, self.table.get(*key), prior, carry);
        }
        let project = sink.add_context(PROJECT, self.table.get(keys.project), 0.0, 1.0);
        let time_of_day = sink.add_context(
            TIME_OF_DAY,
            self.time_of_day.get(keys.time_of_day),
            0.0,
            1.0,
        );
        let procedure_context = keys.procedure.and_then(|key| self.table.get(key));
        let procedure = sink.add_context(PROCEDURE, procedure_context, 0.0, 1.0);
        let recency_total = self.add_recency(sink);

        let mut scale = [1.0; LEARNED_EXPERTS];
        let mut floor = [
            carry * uniform_over_slots,
            project * uniform_over_slots,
            time_of_day * uniform_over_slots,
            0.0,
            procedure * uniform_over_slots,
        ];
        if recency_total > 0.0 {
            scale[RECENCY] = 1.0 / recency_total;
        } else {
            floor[RECENCY] = uniform_over_slots;
        }

        let symbol_count = symbol_slots - usize::from(keys.last.is_some());
        if let Some(last) = keys.last {
            let parts = sink.parts_of(last.0);
            for expert in 0..LEARNED_EXPERTS {
                let part = parts
                    .and_then(|parts| parts.get(expert))
                    .copied()
                    .unwrap_or(0.0);
                let (Some(scale), Some(floor)) = (scale.get_mut(expert), floor.get_mut(expert))
                else {
                    continue;
                };
                let remainder = 1.0 - (part * *scale + *floor);
                if remainder > DEGENERATE_REMAINDER {
                    *scale /= remainder;
                    *floor /= remainder;
                } else {
                    *scale = 0.0;
                    *floor = 1.0 / symbol_count as f32;
                }
            }
        }
        ExpertForm {
            scale,
            floor,
            symbol_count,
        }
    }

    /// E4: Σ exp(−age / τ) over the newest actions. Returns the total weight.
    fn add_recency(&self, sink: &mut impl MassSink) -> f32 {
        let ratio = (-1.0 / self.config.recency_time_constant.max(f32::MIN_POSITIVE)).exp();
        let mut weight = 1.0;
        let mut total = 0.0;
        for symbol in self.history.iter().rev().take(self.config.recency_window) {
            sink.add(symbol.0, RECENCY, weight);
            total += weight;
            weight *= ratio;
        }
        total
    }

    /// The full distribution, for predictions and calibration records.
    pub(crate) fn mixture(
        &self,
        keys: &ContextKeys,
        active: Micros,
        mixing: &FixedShare,
    ) -> Mixture {
        let mut candidates = CandidateSet::new();
        let form = self.collect(keys, active, &mut candidates);
        let uniform_weight = self.config.uniform_weight;
        let weights = mixing
            .weights()
            .map(|weight| weight * (1.0 - uniform_weight));
        let uniform = uniform_weight / form.symbol_count as f32;
        let background = uniform
            + weights
                .iter()
                .zip(&form.floor)
                .map(|(w, f)| w * f)
                .sum::<f32>();
        Mixture {
            candidates,
            form,
            weights,
            uniform,
            background,
            excluded: keys.last.map_or(NO_SYMBOL, |symbol| symbol.0),
        }
    }

    /// The probability that each learned expert gives to `observed`, without the full
    /// distribution. `None` stands for an action that the vocabulary does not know yet.
    pub(crate) fn expert_likelihoods(
        &self,
        keys: &ContextKeys,
        active: Micros,
        observed: Option<u16>,
    ) -> Parts {
        let observed = observed.unwrap_or(NO_SYMBOL);
        let last = keys.last.map_or(NO_SYMBOL, |symbol| symbol.0);
        let mut targets = TargetMasses::new(last, observed);
        let form = self.collect(keys, active, &mut targets);
        form.likelihoods(targets.parts_of(observed))
    }
}

pub(crate) struct Mixture {
    candidates: CandidateSet,
    form: ExpertForm,
    /// Fixed Share weights times (1 − ε).
    weights: Parts,
    uniform: f32,
    background: f32,
    excluded: u16,
}

impl Mixture {
    fn probability_from(&self, parts: &Parts) -> f32 {
        let mut probability = self.background;
        for ((part, scale), weight) in parts.iter().zip(&self.form.scale).zip(&self.weights) {
            probability += weight * scale * part;
        }
        probability
    }

    /// `None` stands for an action that the vocabulary does not know yet.
    pub(crate) fn probability_of(&self, symbol: Option<u16>) -> f32 {
        symbol
            .and_then(|symbol| self.candidates.parts_of(symbol))
            .map_or(self.background, |parts| self.probability_from(parts))
    }

    pub(crate) fn expert_likelihoods(&self, symbol: Option<u16>) -> Parts {
        self.form
            .likelihoods(symbol.and_then(|symbol| self.candidates.parts_of(symbol)))
    }

    /// The candidates and their (uncalibrated) probabilities, without the last action.
    pub(crate) fn candidates(&self) -> impl Iterator<Item = (u16, f32)> + '_ {
        self.candidates
            .iter()
            .filter(|(symbol, _)| *symbol != self.excluded)
            .map(|(symbol, parts)| (symbol, self.probability_from(parts)))
    }

    /// The summary for calibration, and the most probable candidate.
    pub(crate) fn summary(&self) -> (DistributionSummary, Option<u16>) {
        let mut summary = DistributionSummary {
            background: self.background,
            ..DistributionSummary::default()
        };
        let mut top: Option<(u16, f32)> = None;
        let mut candidate_count = 0;
        for (symbol, probability) in self.candidates() {
            summary.insert(probability);
            candidate_count += 1;
            if top.is_none_or(|(_, highest)| probability > highest) {
                top = Some((symbol, probability));
            }
        }
        summary.background_count = self.form.symbol_count.saturating_sub(candidate_count) as f32;
        (summary, top.map(|(symbol, _)| symbol))
    }

    pub(crate) fn source(&self, symbol: u16) -> Expert {
        let parts = self.candidates.parts_of(symbol);
        let mut best = (Expert::Uniform, self.uniform);
        for (expert, (index, weight)) in Expert::LEARNED
            .into_iter()
            .zip(self.weights.iter().enumerate())
        {
            let mass = weight * self.form.probability(index, parts);
            if mass > best.1 {
                best = (expert, mass);
            }
        }
        best.0
    }
}
