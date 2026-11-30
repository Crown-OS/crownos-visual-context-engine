use crate::calibration::bin_of;
use crate::evaluation::Evaluation;
use crate::predictor::Score;
use crate::util::narrow::to_f32;

const ECE_BINS: usize = 10;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Metrics {
    predictions: usize,
    log_loss: f64,
    hits_at: [usize; 3],
    reciprocal_rank: f64,
    /// Per bin: the sum of top confidences and the number of top hits.
    bins: [(f64, f64); ECE_BINS],
}

impl Metrics {
    pub(crate) fn record(&mut self, score: &Score) {
        self.predictions += 1;
        self.log_loss -= f64::from(score.probability.max(f32::MIN_POSITIVE)).ln();
        if let Some(rank) = score.rank {
            for (hits, cutoff) in self.hits_at.iter_mut().zip([1, 3, 5]) {
                if rank < cutoff {
                    *hits += 1;
                }
            }
            self.reciprocal_rank += 1.0 / (rank + 1) as f64;
        }
        if let Some(confidence) = score.top_probability
            && let Some((confidence_sum, hit_sum)) = self.bins.get_mut(bin_of(confidence))
        {
            *confidence_sum += f64::from(confidence);
            *hit_sum += if score.rank == Some(0) { 1.0 } else { 0.0 };
        }
    }

    pub(crate) fn finish(&self) -> Evaluation {
        let count = self.predictions.max(1) as f64;
        let mean = |total: f64| to_f32(total / count);
        let [hit_at_1, hit_at_3, hit_at_5] = self.hits_at.map(|hits| mean(hits as f64));
        Evaluation {
            predictions: self.predictions,
            log_loss: mean(self.log_loss),
            hit_at_1,
            hit_at_3,
            hit_at_5,
            mrr: mean(self.reciprocal_rank),
            ece: mean(
                self.bins
                    .iter()
                    .map(|(confidence, hits)| (hits - confidence).abs())
                    .sum(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_and_reciprocal_ranks_are_averaged() {
        let mut metrics = Metrics::default();
        for rank in [Some(0), Some(2), None, Some(4)] {
            metrics.record(&Score {
                probability: 0.5,
                rank,
                top_probability: Some(0.5),
            });
        }
        let evaluation = metrics.finish();
        assert_eq!(evaluation.predictions, 4);
        assert!((evaluation.hit_at_1 - 0.25).abs() < 1e-6);
        assert!((evaluation.hit_at_3 - 0.5).abs() < 1e-6);
        assert!((evaluation.hit_at_5 - 0.75).abs() < 1e-6);
        assert!((evaluation.mrr - (1.0f32 + 1.0 / 3.0 + 1.0 / 5.0) / 4.0).abs() < 1e-6);
        assert!((evaluation.log_loss - std::f32::consts::LN_2).abs() < 1e-6);
        assert!((evaluation.ece - 0.25).abs() < 1e-6);
    }
}
