use context_core::{Micros, ProjectId, Timestamp};
use serde::{Deserialize, Serialize};

/// What the predictor knows about the moment of a prediction or an observation, apart from
/// the action history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredictionContext {
    pub project: Option<ProjectId>,
    /// The time of the prediction. [`crate::Predictor::observe`] uses the time of the action
    /// instead.
    pub at: Timestamp,
    /// Local time minus UTC, for the hour bucket and the weekday of E3.
    pub utc_offset: Micros,
    /// True for the first action of a session. It selects the session-start weight set and
    /// the session-start contexts of E3.
    pub session_start: bool,
}

impl PredictionContext {
    pub const fn new(at: Timestamp) -> Self {
        Self {
            project: None,
            at,
            utc_offset: Micros::ZERO,
            session_start: false,
        }
    }
}
