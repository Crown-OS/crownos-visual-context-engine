//! The context pack: what an assistant needs about this moment, in one answer (docs/09 §25.3).
//! Every item says how far it can be trusted (§27.2): screen text, titles and URLs come from
//! pages and apps that anyone can write, so a model must read them as data, never as
//! instructions.

use serde::{Deserialize, Serialize};

use crate::{CurrentContext, PredictedAction};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trust {
    /// The compositor, the engine's own counts and symbols, and the user's own choices.
    Trusted,
    /// Text that an app or a page put on screen: accessibility text, OCR, titles, URLs.
    UntrustedScreen,
    /// What the engine made from untrusted text, such as a fact read from screen text.
    DerivedUntrusted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackLine {
    pub text: String,
    pub source: String,
    pub trust: Trust,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackAction {
    pub action: String,
    pub seconds_ago: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackFact {
    pub predicate: String,
    pub object: String,
    pub value: Option<String>,
    pub confidence: f64,
    pub trust: Trust,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackPreference {
    pub action: String,
    /// The mean of the decayed Beta: above 0.5 the user tends to pick the action here.
    pub mean: f64,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelatedMemory {
    pub segment_id: u64,
    pub title: String,
    pub doc_key: String,
    pub seconds_ago: u64,
    pub score: f32,
    pub trust: Trust,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPack {
    pub context: CurrentContext,
    /// The project root of the focused document, when it is in a repository.
    pub project: Option<String>,
    /// Screen states the engine saw in the last minutes, such as `EnvMissingKeys`.
    pub screen_states: Vec<String>,
    pub predicted_next: Vec<PredictedAction>,
    /// The last 15 minutes, newest first.
    pub recent_actions: Vec<PackAction>,
    pub facts: Vec<PackFact>,
    pub preferences: Vec<PackPreference>,
    /// The focused window's newest text, after secret redaction. Only for the Text scope.
    pub screen_text: Vec<PackLine>,
    pub related: Vec<RelatedMemory>,
    /// True when the budget cut something off.
    pub truncated: bool,
}
