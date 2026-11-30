//! The prequential evaluator (docs/09 §24.5): replay a log in time order, score the
//! prediction for each action, then learn the action. Baselines get the same stream.

mod baselines;
mod metrics;

use context_core::{TimedAction, Vocabulary};
use serde::{Deserialize, Serialize};

use crate::config::PredictorConfig;
use crate::context::PredictionContext;
use crate::predictor::Predictor;
use crate::util::calendar::local_day;

use baselines::{Baseline, Markov, MostFrequent, MostRecent};
use metrics::Metrics;

/// One action of a replayed log and its context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedAction {
    pub action: TimedAction,
    pub context: PredictionContext,
}

/// Prequential scores of one model. Only actions that can be pill targets are scored. All
/// actions are learned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    pub predictions: usize,
    /// Mean −ln p(true next action), in nats.
    pub log_loss: f32,
    pub hit_at_1: f32,
    pub hit_at_3: f32,
    pub hit_at_5: f32,
    /// Mean reciprocal rank; an action that is not ranked counts as zero.
    pub mrr: f32,
    /// Expected calibration error of the top prediction, 10 bins.
    pub ece: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub ppm_mix: Evaluation,
    pub most_recent: Evaluation,
    pub most_frequent: Evaluation,
    pub markov: Evaluation,
}

/// Replays `stream` through a new [`Predictor`] and the three baselines. The predictor is
/// recalibrated at each local midnight, as the daemon does each night.
pub fn evaluate(stream: &[ObservedAction], config: &PredictorConfig) -> EvaluationReport {
    let mut predictor = Predictor::new(config.clone());
    let mut vocabulary = Vocabulary::new();
    let mut most_recent = MostRecent::default();
    let mut most_frequent = MostFrequent::default();
    let mut markov = Markov::default();
    let mut metrics = [Metrics::default(); 4];
    let mut previous = None;
    let mut current_day = None;
    for observed in stream {
        let at = observed.action.at();
        let day = local_day(at, observed.context.utc_offset);
        if current_day.is_some_and(|current| current != day) {
            predictor.recalibrate();
        }
        current_day = Some(day);

        let symbol_slots = vocabulary.len() + 1;
        let symbol = vocabulary.intern(observed.action.action()).specific.0;
        if previous == Some(symbol) {
            predictor.observe(&observed.action, &observed.context);
            continue;
        }
        if !observed.action.action().is_context_only() {
            let context = PredictionContext {
                at,
                ..observed.context
            };
            let [ppm_mix, recent, frequent, order_one] = &mut metrics;
            ppm_mix.record(&predictor.score(&context, observed.action.action()));
            let baselines: [(&dyn Baseline, &mut Metrics); 3] = [
                (&most_recent, recent),
                (&most_frequent, frequent),
                (&markov, order_one),
            ];
            for (baseline, metrics) in baselines {
                let score = baselines::score(baseline, previous, symbol, symbol_slots, &vocabulary);
                metrics.record(&score);
            }
        }
        predictor.observe(&observed.action, &observed.context);
        most_recent.learn(previous, symbol);
        most_frequent.learn(previous, symbol);
        markov.learn(previous, symbol);
        previous = Some(symbol);
    }
    let [ppm_mix, most_recent, most_frequent, markov] = metrics.map(|metrics| metrics.finish());
    EvaluationReport {
        ppm_mix,
        most_recent,
        most_frequent,
        markov,
    }
}
