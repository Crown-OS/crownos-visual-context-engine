use context_core::Action;

use crate::calibration::Calibrator;
use crate::context::PredictionContext;
use crate::predictor::Predictor;
use crate::predictor::mixture::Mixture;

/// How the predictor ranked one true next action, for the evaluator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Score {
    /// The calibrated probability of the true action.
    pub(crate) probability: f32,
    /// The position of the true action among the pill targets, from 0.
    pub(crate) rank: Option<usize>,
    pub(crate) top_probability: Option<f32>,
}

impl Predictor {
    pub(crate) fn calibrated_mixture(&self, context: &PredictionContext) -> (Mixture, Calibrator) {
        let active = self.active_time_at(context.at);
        let keys = self.keys(context, context.at);
        let mixture = self.mixture(&keys, active, self.weights(context.session_start));
        let (summary, _) = mixture.summary();
        let calibrator = self.calibration.calibrator(&summary);
        (mixture, calibrator)
    }

    /// Scores `action` as the next action, before the predictor learns it.
    pub(crate) fn score(&self, context: &PredictionContext, action: &Action) -> Score {
        let (mixture, calibrator) = self.calibrated_mixture(context);
        let observed = self.lookup(action).map(|symbol| symbol.0);
        let mut targets: Vec<(u16, f32)> = mixture
            .candidates()
            .filter(|(symbol, _)| self.is_target(*symbol))
            .collect();
        targets.sort_unstable_by(|left, right| right.1.total_cmp(&left.1));
        Score {
            probability: calibrator.apply(mixture.probability_of(observed)),
            rank: observed
                .and_then(|observed| targets.iter().position(|(symbol, _)| *symbol == observed)),
            top_probability: targets
                .first()
                .map(|(_, probability)| calibrator.apply(*probability)),
        }
    }
}
