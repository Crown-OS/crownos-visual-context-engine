use serde::{Deserialize, Serialize};

/// E1 to E5. E6, the uniform expert, has the fixed weight ε and does not learn.
pub(crate) const LEARNED_EXPERTS: usize = 5;

/// Fixed Share (Herbster and Warmuth 1998): `w ← w · p^η`, normalise, then mix a share back
/// to uniform. The share lets an expert that lost its weight recover fast.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FixedShare {
    weights: [f32; LEARNED_EXPERTS],
}

impl FixedShare {
    const UNIFORM: f32 = 1.0 / LEARNED_EXPERTS as f32;

    pub(crate) const fn uniform() -> Self {
        Self {
            weights: [Self::UNIFORM; LEARNED_EXPERTS],
        }
    }

    pub(crate) const fn weights(&self) -> &[f32; LEARNED_EXPERTS] {
        &self.weights
    }

    /// `likelihoods` are the probabilities that each expert gave to the observed action.
    pub(crate) fn update(
        &mut self,
        likelihoods: &[f32; LEARNED_EXPERTS],
        learning_rate: f32,
        share: f32,
    ) {
        let plain_product = (learning_rate - 1.0).abs() < f32::EPSILON;
        for (weight, likelihood) in self.weights.iter_mut().zip(likelihoods) {
            let likelihood = likelihood.max(f32::MIN_POSITIVE);
            *weight *= if plain_product {
                likelihood
            } else {
                likelihood.powf(learning_rate)
            };
        }
        let total: f32 = self.weights.iter().sum();
        if !(total.is_finite() && total > 0.0) {
            *self = Self::uniform();
            return;
        }
        for weight in &mut self.weights {
            *weight = (1.0 - share) * (*weight / total) + share * Self::UNIFORM;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_better_expert_gains_weight_and_the_others_keep_the_share() {
        let mut mixing = FixedShare::uniform();
        for _ in 0..50 {
            mixing.update(&[0.9, 0.1, 0.1, 0.0, 0.1], 1.0, 0.01);
        }
        let weights = mixing.weights();
        assert!(weights[0] > 0.95);
        assert!(weights[3] >= 0.01 / LEARNED_EXPERTS as f32 - 1e-6);
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn weights_recover_after_a_change() {
        let mut mixing = FixedShare::uniform();
        for _ in 0..200 {
            mixing.update(&[0.9, 0.05, 0.05, 0.05, 0.05], 1.0, 0.01);
        }
        let mut steps = 0;
        while mixing.weights()[1] < 0.5 && steps < 100 {
            mixing.update(&[0.05, 0.9, 0.05, 0.05, 0.05], 1.0, 0.01);
            steps += 1;
        }
        assert!(steps < 10, "recovery took {steps} steps");
    }
}
