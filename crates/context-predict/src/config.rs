use context_core::{Action, Micros};
use serde::{Deserialize, Serialize};

const DAY: Micros = Micros::from_secs(86_400);

/// A known successor, such as `git commit` → `git push`. The first time the predictor sees
/// `antecedent`, it adds [`PredictorConfig::prior_count`] for `consequent` in the order-1
/// context of `antecedent`. The pseudo-count then decays like real counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuccessorPrior {
    pub antecedent: Action,
    pub consequent: Action,
}

impl SuccessorPrior {
    fn commands(antecedent: &str, consequent: &str) -> Self {
        Self {
            antecedent: Action::RunInTerminal {
                command_head: antecedent.to_owned(),
            },
            consequent: Action::RunInTerminal {
                command_head: consequent.to_owned(),
            },
        }
    }

    pub fn defaults() -> Vec<Self> {
        vec![
            Self::commands("git add", "git commit"),
            Self::commands("git commit", "git push"),
            Self::commands("git fetch", "git merge"),
            Self::commands("git stash", "git pull"),
            Self::commands("npm install", "npm run"),
            Self {
                antecedent: Action::Copy,
                consequent: Action::PasteBurst,
            },
        ]
    }
}

/// The parameters of `ppm-mix`. The defaults are the values of docs/09 §24.3.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictorConfig {
    /// The most contexts that the context table keeps (E1, E2 and E5 together).
    pub max_contexts: usize,
    /// The half-life of E1, E2 and E5, in active time.
    pub sequence_half_life: Micros,
    /// The half-life of E3, in active time.
    pub time_of_day_half_life: Micros,
    /// An extra escape pseudo-count for the E1 contexts of order 2 and 3. PPM-C trusts a
    /// context that it saw once with half of the mass, and in noisy streams most long contexts
    /// are seen once. With this prior a long context must be seen more than once before it
    /// takes over from the shorter ones.
    pub long_context_escape_prior: f32,
    /// The longest gap between two actions that counts as active time.
    pub idle_gap: Micros,
    /// E4 looks at this many of the newest actions.
    pub recency_window: usize,
    /// τ of E4, in actions.
    pub recency_time_constant: f32,
    /// ε, the fixed weight of the uniform expert E6.
    pub uniform_weight: f32,
    /// η of Fixed Share.
    pub learning_rate: f32,
    /// The share of weight that Fixed Share mixes back to uniform after each update.
    pub weight_share: f32,
    /// The number of prequential predictions that the temperature is fitted on.
    pub calibration_window: usize,
    /// One observation in this many keeps a calibration record. A record needs the full
    /// distribution, which costs about half of an observation; the other observations only
    /// need the probability of the observed action. 1 records each observation.
    pub calibration_sample_interval: usize,
    pub priors: Vec<SuccessorPrior>,
    /// The pseudo-count of each prior successor.
    pub prior_count: f32,
    /// A mined next step with confidence c starts with the pseudo-count
    /// `c × procedure_seed_count` in E5.
    pub procedure_seed_count: f32,
}

impl Default for PredictorConfig {
    fn default() -> Self {
        Self {
            max_contexts: 32_768,
            sequence_half_life: Micros(14 * DAY.0),
            time_of_day_half_life: Micros(30 * DAY.0),
            long_context_escape_prior: 2.0,
            idle_gap: Micros::from_secs(5 * 60),
            recency_window: 50,
            recency_time_constant: 10.0,
            uniform_weight: 1e-3,
            learning_rate: 1.0,
            weight_share: 0.01,
            calibration_window: 2_000,
            calibration_sample_interval: 4,
            priors: SuccessorPrior::defaults(),
            prior_count: 0.5,
            procedure_seed_count: 2.0,
        }
    }
}
