//! One temperature for the mixture, fitted by 1-D negative log-likelihood minimisation on the
//! last prequential predictions, and the expected calibration error (ECE) over 10 bins.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::util::narrow::to_f32;

pub(crate) const SUMMARY_TOP: usize = 8;
const ECE_BINS: usize = 10;
const MINIMUM_RECORDS: usize = 50;
const SHARPNESS_RANGE: (f64, f64) = (0.05, 5.0);
const SEARCH_STEPS: usize = 60;

/// A compact form of one predicted distribution: the top candidates exactly, the other
/// candidates as an equal split of their mass, and the symbols that no expert named
/// (`background`, all equal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct DistributionSummary {
    pub(crate) top: [f32; SUMMARY_TOP],
    pub(crate) other_mass: f32,
    pub(crate) other_count: f32,
    pub(crate) background: f32,
    pub(crate) background_count: f32,
}

impl DistributionSummary {
    /// Adds one candidate probability to the top list or to the other mass.
    pub(crate) fn insert(&mut self, probability: f32) {
        let Some(lowest) = self.top.last_mut() else {
            return;
        };
        let pushed_out = if probability > *lowest {
            std::mem::replace(lowest, probability)
        } else {
            probability
        };
        if pushed_out > 0.0 {
            self.other_mass += pushed_out;
            self.other_count += 1.0;
        }
        let mut position = SUMMARY_TOP - 1;
        while position > 0 {
            let (Some(&above), Some(&here)) = (self.top.get(position - 1), self.top.get(position))
            else {
                break;
            };
            if above >= here {
                break;
            }
            self.top.swap(position - 1, position);
            position -= 1;
        }
    }

    pub(crate) fn highest(&self) -> f32 {
        self.top.first().copied().unwrap_or_default()
    }

    /// `Σ p^β` over all symbols.
    pub(crate) fn tempered_normaliser(&self, sharpness: f64) -> f64 {
        let tempered = |probability: f32| f64::from(probability).powf(sharpness);
        let top: f64 = self
            .top
            .iter()
            .filter(|p| **p > 0.0)
            .map(|p| tempered(*p))
            .sum();
        let group = |mass: f32, count: f32| {
            if mass > 0.0 && count > 0.0 {
                f64::from(count) * tempered(mass / count)
            } else {
                0.0
            }
        };
        top + group(self.other_mass, self.other_count)
            + group(
                self.background * self.background_count,
                self.background_count,
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct CalibrationRecord {
    summary: DistributionSummary,
    observed_probability: f32,
    top_was_observed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Calibration {
    /// β = 1 / temperature.
    sharpness: f32,
    window: usize,
    sample_interval: u32,
    observations_since_sample: u32,
    records: VecDeque<CalibrationRecord>,
}

impl Calibration {
    pub(crate) fn new(window: usize, sample_interval: usize) -> Self {
        Self {
            sharpness: 1.0,
            window: window.max(1),
            sample_interval: u32::try_from(sample_interval.max(1)).unwrap_or(u32::MAX),
            observations_since_sample: 0,
            records: VecDeque::with_capacity(window.max(1)),
        }
    }

    /// True for one call in `sample_interval`: that observation gets a record.
    pub(crate) const fn take_sample_turn(&mut self) -> bool {
        self.observations_since_sample += 1;
        if self.observations_since_sample >= self.sample_interval {
            self.observations_since_sample = 0;
            true
        } else {
            false
        }
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        self.records.capacity() * size_of::<CalibrationRecord>()
    }

    pub(crate) fn temperature(&self) -> f32 {
        1.0 / self.sharpness
    }

    pub(crate) fn record(
        &mut self,
        summary: DistributionSummary,
        observed_probability: f32,
        top_was_observed: bool,
    ) {
        if self.records.len() >= self.window {
            self.records.pop_front();
        }
        self.records.push_back(CalibrationRecord {
            summary,
            observed_probability,
            top_was_observed,
        });
    }

    /// Calibrated probabilities `p^β / Σ p^β` for one distribution.
    pub(crate) fn calibrator(&self, summary: &DistributionSummary) -> Calibrator {
        let sharpness = f64::from(self.sharpness);
        Calibrator {
            sharpness,
            normaliser: summary
                .tempered_normaliser(sharpness)
                .max(f64::MIN_POSITIVE),
        }
    }

    /// Golden-section search for β. The mean NLL is convex in β, because log Σ exp(β ln p)
    /// is convex and −β ln p_observed is linear.
    pub(crate) fn recalibrate(&mut self) {
        if self.records.len() < MINIMUM_RECORDS {
            return;
        }
        let inverse_golden = (5f64.sqrt() - 1.0) / 2.0;
        let (mut low, mut high) = SHARPNESS_RANGE;
        let mut left = high - inverse_golden * (high - low);
        let mut right = low + inverse_golden * (high - low);
        let mut left_loss = self.mean_negative_log_likelihood(left);
        let mut right_loss = self.mean_negative_log_likelihood(right);
        for _ in 0..SEARCH_STEPS {
            if left_loss < right_loss {
                high = right;
                right = left;
                right_loss = left_loss;
                left = high - inverse_golden * (high - low);
                left_loss = self.mean_negative_log_likelihood(left);
            } else {
                low = left;
                left = right;
                left_loss = right_loss;
                right = low + inverse_golden * (high - low);
                right_loss = self.mean_negative_log_likelihood(right);
            }
        }
        self.sharpness = to_f32((low + high) / 2.0);
    }

    fn mean_negative_log_likelihood(&self, sharpness: f64) -> f64 {
        let total: f64 = self
            .records
            .iter()
            .map(|record| {
                let observed = f64::from(record.observed_probability).max(f64::MIN_POSITIVE);
                let normaliser = record.summary.tempered_normaliser(sharpness);
                normaliser.max(f64::MIN_POSITIVE).ln() - sharpness * observed.ln()
            })
            .sum();
        total / self.records.len().max(1) as f64
    }

    /// ECE of the top prediction over 10 equal-width confidence bins.
    pub(crate) fn expected_calibration_error(&self) -> f32 {
        let mut bins = [(0.0f64, 0.0f64); ECE_BINS];
        for record in &self.records {
            let confidence = self
                .calibrator(&record.summary)
                .apply(record.summary.highest());
            let bin = bin_of(confidence);
            if let Some((confidence_sum, hit_sum)) = bins.get_mut(bin) {
                *confidence_sum += f64::from(confidence);
                *hit_sum += if record.top_was_observed { 1.0 } else { 0.0 };
            }
        }
        let gap: f64 = bins
            .iter()
            .map(|(confidence, hits)| (hits - confidence).abs())
            .sum();
        to_f32(gap / self.records.len().max(1) as f64)
    }
}

pub(crate) fn bin_of(confidence: f32) -> usize {
    let confidence = f64::from(confidence);
    (1..ECE_BINS)
        .take_while(|edge| *edge as f64 / ECE_BINS as f64 <= confidence)
        .count()
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Calibrator {
    sharpness: f64,
    normaliser: f64,
}

impl Calibrator {
    pub(crate) fn apply(&self, probability: f32) -> f32 {
        let tempered = f64::from(probability).powf(self.sharpness) / self.normaliser;
        to_f32(tempered.min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(top: &[f32], background: f32, background_count: f32) -> DistributionSummary {
        let mut summary = DistributionSummary {
            background,
            background_count,
            ..DistributionSummary::default()
        };
        for probability in top {
            summary.insert(*probability);
        }
        summary
    }

    #[test]
    fn the_summary_keeps_the_top_sorted_and_the_rest_as_mass() {
        let probabilities: Vec<f32> = (1..=10).map(|step| step as f32 / 100.0).collect();
        let summary = summary(&probabilities, 0.0, 0.0);
        assert_eq!(summary.highest(), 0.10);
        assert!(
            summary
                .top
                .windows(2)
                .all(|pair| pair.first() >= pair.get(1))
        );
        assert!((summary.other_mass - 0.03).abs() < 1e-6);
        assert_eq!(summary.other_count, 2.0);
    }

    #[test]
    fn an_overconfident_model_gets_a_temperature_above_one() {
        let mut calibration = Calibration::new(2000, 1);
        let overconfident = summary(&[0.9, 0.05, 0.05], 0.0, 0.0);
        for step in 0..1000 {
            let top_was_observed = step % 2 == 0;
            let observed = if top_was_observed { 0.9 } else { 0.05 };
            calibration.record(overconfident, observed, top_was_observed);
        }
        let before = calibration.expected_calibration_error();
        calibration.recalibrate();
        assert!(calibration.temperature() > 1.0);
        let after = calibration.expected_calibration_error();
        assert!(after < before, "ECE {before} → {after}");
        assert!(after < 0.05);
    }

    #[test]
    fn bins_cover_zero_to_one() {
        assert_eq!(bin_of(0.0), 0);
        assert_eq!(bin_of(0.15), 1);
        assert_eq!(bin_of(1.0), ECE_BINS - 1);
    }

    #[test]
    fn calibrated_probabilities_sum_to_one_at_temperature_one() {
        let calibration = Calibration::new(10, 1);
        let summary = summary(&[0.5, 0.3], 0.01, 20.0);
        let calibrator = calibration.calibrator(&summary);
        let total = calibrator.apply(0.5) + calibrator.apply(0.3) + 20.0 * calibrator.apply(0.01);
        assert!((total - 1.0).abs() < 1e-5);
    }
}
