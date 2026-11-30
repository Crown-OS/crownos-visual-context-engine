mod candidates;
mod keys;
mod mixture;
mod priors;
mod scoring;
mod snapshot;

use std::collections::VecDeque;

use context_core::{Action, ActionSymbol, Micros, TimedAction, Timestamp, Vocabulary};
use serde::{Deserialize, Serialize};

use crate::calibration::Calibration;
use crate::config::PredictorConfig;
use crate::context::PredictionContext;
use crate::mixing::FixedShare;
use crate::model::context_table::ContextTable;
use crate::model::forward_decay::ForwardDecay;
use crate::model::slot_set::SlotSet;
use crate::prediction::Prediction;
use crate::procedures::Procedure;
use crate::util::calendar::day_part;
use crate::util::prehashed::PrehashedSet;

pub(crate) use scoring::Score;

use keys::{ContextKeys, PROCEDURE_PREFIX_LIMIT, SEQUENCE_ORDERS, TIME_OF_DAY_CONTEXTS};

/// The `ppm-mix` next-action predictor (docs/09 §24.3). It learns online from each observed
/// action and keeps no raw input. Serialise it with [`Predictor::snapshot`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Predictor {
    config: PredictorConfig,
    vocabulary: Vocabulary,
    /// E1, E2 and E5.
    table: ContextTable,
    sequence_decay: ForwardDecay,
    /// E3, one slot set per hour bucket, weekday or weekend, and session start.
    time_of_day: Vec<SlotSet>,
    time_of_day_decay: ForwardDecay,
    procedure_prefixes: PrehashedSet,
    /// The newest specific symbols, oldest first.
    history: VecDeque<ActionSymbol>,
    active_time: Micros,
    last_seen: Option<Timestamp>,
    session_start_weights: FixedShare,
    in_session_weights: FixedShare,
    calibration: Calibration,
}

impl Predictor {
    pub fn new(config: PredictorConfig) -> Self {
        Self {
            vocabulary: Vocabulary::new(),
            table: ContextTable::with_capacity(config.max_contexts),
            sequence_decay: ForwardDecay::with_half_life(config.sequence_half_life),
            time_of_day: vec![SlotSet::default(); TIME_OF_DAY_CONTEXTS],
            time_of_day_decay: ForwardDecay::with_half_life(config.time_of_day_half_life),
            procedure_prefixes: PrehashedSet::default(),
            history: VecDeque::new(),
            active_time: Micros::ZERO,
            last_seen: None,
            session_start_weights: FixedShare::uniform(),
            in_session_weights: FixedShare::uniform(),
            calibration: Calibration::new(
                config.calibration_window,
                config.calibration_sample_interval,
            ),
            config,
        }
    }

    /// Learns `action`. First it scores the prediction for it (prequential): this updates the
    /// expert weights and, for one observation in
    /// [`PredictorConfig::calibration_sample_interval`], adds a calibration record. A repeat
    /// of the last action only moves the clock. Agent actions must not come here (docs/09
    /// §23.2).
    pub fn observe(&mut self, action: &TimedAction, context: &PredictionContext) {
        let at = action.at();
        let active = self.active_time_at(at);
        self.active_time = active;
        self.last_seen = Some(at);
        let known = self.lookup(action.action());
        if known.is_some() && known == self.history.back().copied() {
            return;
        }
        self.rescale_if_needed(active);

        let keys = self.keys(context, at);
        let observed = known.map(|symbol| symbol.0);
        let likelihoods = if self.calibration.take_sample_turn() {
            let mixture = self.mixture(&keys, active, self.weights(context.session_start));
            let (summary, top) = mixture.summary();
            let observed_probability = mixture.probability_of(observed);
            self.calibration.record(
                summary,
                observed_probability,
                top.is_some() && top == observed,
            );
            mixture.expert_likelihoods(observed)
        } else {
            self.expert_likelihoods(&keys, active, observed)
        };
        let (learning_rate, share) = (self.config.learning_rate, self.config.weight_share);
        self.weights_mut(context.session_start)
            .update(&likelihoods, learning_rate, share);

        let symbol = match known {
            Some(symbol) => symbol,
            None => self.intern(action.action(), active),
        };
        self.learn(&keys, symbol, active);
        self.history.push_back(symbol);
        while self.history.len() > self.history_limit() {
            self.history.pop_front();
        }
    }

    /// The `count` most probable next actions, most probable first. Context-only actions
    /// (copy, paste, typing, screen states, agent tasks) are never returned. Each probability
    /// is calibrated and is the probability that the action is the very next one.
    pub fn predict(&self, context: &PredictionContext, count: usize) -> Vec<Prediction<'_>> {
        if count == 0 {
            return Vec::new();
        }
        let (mixture, calibrator) = self.calibrated_mixture(context);
        let mut targets: Vec<(u16, f32)> = mixture
            .candidates()
            .filter(|(symbol, _)| self.is_target(*symbol))
            .collect();
        let descending = |left: &(u16, f32), right: &(u16, f32)| right.1.total_cmp(&left.1);
        if targets.len() > count {
            targets.select_nth_unstable_by(count - 1, descending);
            targets.truncate(count);
        }
        targets.sort_unstable_by(descending);
        targets
            .into_iter()
            .filter_map(|(symbol, probability)| {
                Some(Prediction {
                    symbol: ActionSymbol(symbol),
                    action: self.vocabulary.action(ActionSymbol(symbol))?,
                    probability: calibrator.apply(probability),
                    source: mixture.source(symbol),
                })
            })
            .collect()
    }

    /// Replaces the procedures of E5. A prefix that is new starts with the mined confidence
    /// as a pseudo-count. A prefix that was already known keeps what it learned. Prefixes
    /// that are not mined again stop matching, and their contexts decay.
    pub fn set_procedures(&mut self, procedures: &[Procedure]) {
        let active = self.active_time;
        let seed = self.config.procedure_seed_count * self.sequence_decay.increment(active);
        let mut prefixes = PrehashedSet::default();
        let mut symbols = Vec::new();
        for procedure in procedures {
            symbols.clear();
            for step in &procedure.steps {
                symbols.push(self.intern(step, active));
            }
            for (prefix_length, confidence) in
                (1..=PROCEDURE_PREFIX_LIMIT).zip(&procedure.next_step_confidence)
            {
                let (Some(prefix), Some(next)) =
                    (symbols.get(..prefix_length), symbols.get(prefix_length))
                else {
                    break;
                };
                let Some(key) = keys::procedure_key(prefix) else {
                    continue;
                };
                prefixes.insert(key);
                if !self.procedure_prefixes.contains(&key)
                    && let Some(slots) = self.table.get_or_insert(key)
                {
                    slots.add(next.0, confidence * seed);
                }
            }
        }
        self.procedure_prefixes = prefixes;
    }

    /// Fits the temperature on the calibration window. Run it each night.
    pub fn recalibrate(&mut self) {
        self.calibration.recalibrate();
    }

    /// The expected calibration error of the top prediction over the calibration window,
    /// with the current temperature. Above 0.05 the predictor needs attention.
    pub fn calibration_error(&self) -> f32 {
        self.calibration.expected_calibration_error()
    }

    pub fn temperature(&self) -> f32 {
        self.calibration.temperature()
    }

    /// The vocabulary that gives the meaning of each [`ActionSymbol`].
    pub const fn vocabulary(&self) -> &Vocabulary {
        &self.vocabulary
    }

    pub const fn context_count(&self) -> usize {
        self.table.len()
    }

    pub const fn config(&self) -> &PredictorConfig {
        &self.config
    }

    /// The bytes of the model tables: context table, index, E3, history and calibration
    /// window. The vocabulary is not counted: it grows with the number of distinct actions.
    pub fn memory_bytes(&self) -> usize {
        self.table.memory_bytes()
            + self.time_of_day.capacity() * size_of::<SlotSet>()
            + self.history.capacity() * size_of::<ActionSymbol>()
            + self.procedure_prefixes.capacity() * size_of::<u64>()
            + self.calibration.memory_bytes()
    }

    fn history_limit(&self) -> usize {
        self.config
            .recency_window
            .max(PROCEDURE_PREFIX_LIMIT)
            .max(SEQUENCE_ORDERS)
    }

    fn is_target(&self, symbol: u16) -> bool {
        self.vocabulary
            .action(ActionSymbol(symbol))
            .is_some_and(|action| !action.is_context_only())
    }

    fn active_time_at(&self, at: Timestamp) -> Micros {
        self.last_seen.map_or(self.active_time, |last_seen| {
            let gap = at.since(last_seen).0.min(self.config.idle_gap.0);
            self.active_time.saturating_add(Micros(gap))
        })
    }

    fn keys(&self, context: &PredictionContext, at: Timestamp) -> ContextKeys {
        ContextKeys::new(
            &self.history,
            context.project,
            day_part(at, context.utc_offset),
            context.session_start,
            &self.procedure_prefixes,
        )
    }

    const fn weights(&self, session_start: bool) -> &FixedShare {
        if session_start {
            &self.session_start_weights
        } else {
            &self.in_session_weights
        }
    }

    const fn weights_mut(&mut self, session_start: bool) -> &mut FixedShare {
        if session_start {
            &mut self.session_start_weights
        } else {
            &mut self.in_session_weights
        }
    }

    fn rescale_if_needed(&mut self, active: Micros) {
        if self.sequence_decay.needs_rescale(active) {
            let factor = self.sequence_decay.rescale(active);
            self.table.scale_all(factor);
        }
        if self.time_of_day_decay.needs_rescale(active) {
            let factor = self.time_of_day_decay.rescale(active);
            for slots in &mut self.time_of_day {
                slots.scale(factor);
            }
        }
    }

    fn learn(&mut self, keys: &ContextKeys, symbol: ActionSymbol, active: Micros) {
        let increment = self.sequence_decay.increment(active);
        let table_keys = keys
            .sequence
            .iter()
            .flatten()
            .chain([&keys.project])
            .chain(&keys.procedure);
        for key in table_keys {
            if let Some(slots) = self.table.get_or_insert(*key) {
                slots.add(symbol.0, increment);
            }
        }
        if let Some(slots) = self.time_of_day.get_mut(keys.time_of_day) {
            slots.add(symbol.0, self.time_of_day_decay.increment(active));
        }
    }

    pub(crate) fn lookup(&self, action: &Action) -> Option<ActionSymbol> {
        self.vocabulary.lookup(action).map(|pair| pair.specific)
    }
}

#[cfg(test)]
mod tests;
