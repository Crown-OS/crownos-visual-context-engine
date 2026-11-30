use context_core::{Action, ActionSymbol};
use serde::{Deserialize, Serialize};

/// The six experts of `ppm-mix` (docs/09 §24.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Expert {
    /// E1: PPM-C over orders 0 to 3 of the action stream.
    Sequence,
    /// E2: the project and the previous action.
    Project,
    /// E3: hour bucket, weekday or weekend, and session start.
    TimeOfDay,
    /// E4: actions of the last 50, weighted by exp(−age / τ).
    Recency,
    /// E5: the next step of a mined procedure whose prefix is the newest actions.
    Procedure,
    /// E6: uniform over all known actions, with the fixed weight ε.
    Uniform,
}

impl Expert {
    pub(crate) const LEARNED: [Self; 5] = [
        Self::Sequence,
        Self::Project,
        Self::TimeOfDay,
        Self::Recency,
        Self::Procedure,
    ];
}

/// One candidate next action.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prediction<'a> {
    pub symbol: ActionSymbol,
    pub action: &'a Action,
    /// The calibrated probability that this is the next action.
    pub probability: f32,
    /// The expert that gave the most mass to this action.
    pub source: Expert,
}
