//! What the next-action model answers.

use serde::{Deserialize, Serialize};

/// One likely next action. `action` is the symbol, such as `run_in_terminal(git push)`, and
/// `kind` its variant, such as `run_in_terminal`. `probability` is calibrated; `source` names
/// the expert that gave it most: sequence, project, timeofday, recency, procedure or uniform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictedAction {
    pub action: String,
    pub kind: String,
    pub probability: f32,
    pub source: String,
}
