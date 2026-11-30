use context_core::Micros;
use serde::{Deserialize, Serialize};

use crate::util::narrow::to_f32;

/// Rescale all masses before an increment passes 2^40, far below the `f32` limit of 2^128.
const RESCALE_EXPONENT: f64 = 40.0 * std::f64::consts::LN_2;

/// Forward decay (Cormode, Shkapenyuk, Srivastava, Xu, ICDE 2009) on active time. An event at
/// time `t` adds `exp(λ (t − landmark))`. Multiply a stored mass by `exp(−λ (now − landmark))`
/// to get its mass now. Thus an update never touches old masses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ForwardDecay {
    rate_per_micro: f64,
    landmark: Micros,
}

impl ForwardDecay {
    pub(crate) fn with_half_life(half_life: Micros) -> Self {
        let half_life = half_life.0.max(1) as f64;
        Self {
            rate_per_micro: std::f64::consts::LN_2 / half_life,
            landmark: Micros::ZERO,
        }
    }

    fn exponent(&self, active: Micros) -> f64 {
        self.rate_per_micro * (active.0 - self.landmark.0) as f64
    }

    /// The mass that one event at `active` adds.
    pub(crate) fn increment(&self, active: Micros) -> f32 {
        to_f32(self.exponent(active).exp())
    }

    /// The factor that turns stored masses into masses at `active`.
    pub(crate) fn decay(&self, active: Micros) -> f32 {
        to_f32((-self.exponent(active)).exp())
    }

    pub(crate) fn needs_rescale(&self, active: Micros) -> bool {
        self.exponent(active) > RESCALE_EXPONENT
    }

    /// Moves the landmark to `active`. Multiply all stored masses by the returned factor.
    pub(crate) fn rescale(&mut self, active: Micros) -> f32 {
        let factor = self.decay(active);
        self.landmark = active;
        factor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Micros = Micros::from_secs(86_400);

    #[test]
    fn mass_halves_after_one_half_life() {
        let decay = ForwardDecay::with_half_life(Micros(14 * DAY.0));
        let mass = decay.increment(Micros::ZERO);
        let later = Micros(14 * DAY.0);
        assert!((mass * decay.decay(later) - 0.5).abs() < 1e-5);
        assert!((decay.increment(later) * decay.decay(later) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn rescaling_keeps_masses_now() {
        let mut decay = ForwardDecay::with_half_life(DAY);
        let early = decay.increment(Micros(DAY.0));
        let late = Micros(60 * DAY.0);
        assert!(decay.needs_rescale(late));
        let expected_now = early * decay.decay(late);
        let factor = decay.rescale(late);
        assert!(!decay.needs_rescale(late));
        assert!(((early * factor) * decay.decay(late) - expected_now).abs() < 1e-20);
    }
}
