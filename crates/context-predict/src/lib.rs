//! Next-action prediction for the visual context engine (docs/09 §24): the `ppm-mix`
//! predictor, procedure mining and a prequential evaluator. Pure algorithms over the action
//! vocabulary of `context-core`, with no I/O.

mod calibration;
mod config;
mod context;
mod error;
mod evaluation;
mod mixing;
mod model;
mod prediction;
mod predictor;
mod procedures;
mod util;

pub use config::{PredictorConfig, SuccessorPrior};
pub use context::PredictionContext;
pub use error::PredictError;
pub use evaluation::{Evaluation, EvaluationReport, ObservedAction, evaluate};
pub use prediction::{Expert, Prediction};
pub use predictor::Predictor;
pub use procedures::{MiningConfig, Procedure, mine_procedures};
