//! Builds the context pack from memory and the warm store, without a search (docs/09 §25.3).
//! The budget is in tokens, counted as four characters each; what does not fit goes, in this
//! order of keeping: screen states, predictions, recent actions, facts, preferences, screen
//! text, related memories.

use context_core::{Action, Timestamp};
use context_protocol::{
    ContextPack, CurrentContext, PackAction, PackFact, PackLine, PackPreference, RelatedMemory,
    Trust,
};
use context_semantic::{EntityKind, EntityName};
use context_store::{Store, StoreError};

use crate::shared::Shared;

const CHARS_PER_TOKEN: usize = 4;
const PREDICTIONS: usize = 5;
const MAX_FACTS: u32 = 20;
const MAX_SCREEN_LINES: u32 = 40;
const SCREEN_STATE_SPAN_SECONDS: u64 = 5 * 60;
const KEY_FILE_SOURCE: &str = "key_file";
/// Facts that the compositor or the file system gave; the others come from screen text.
const TRUSTED_PREDICATES: [&str; 3] = ["uses_env_var", "has_file", "visits_site"];

/// What the pack is built from while the engine state is locked; the rest is read after.
pub(crate) struct Snapshot {
    context: CurrentContext,
    project: Option<String>,
    open_segment: Option<context_core::SegmentId>,
    recent_actions: Vec<PackAction>,
    screen_states: Vec<String>,
    predicted_next: Vec<context_protocol::PredictedAction>,
    related: Vec<RelatedMemory>,
}

impl Snapshot {
    pub(crate) fn of(shared: &Shared, context: CurrentContext, now: Timestamp) -> Self {
        let working = shared.engine.working_memory();
        let open = working.segment.as_ref();
        let project = open.and_then(|segment| segment.cwd.clone());
        let recent_actions: Vec<PackAction> = working
            .recent_actions()
            .rev()
            .map(|action| PackAction {
                action: action.action().to_string(),
                seconds_ago: seconds_between(action.at(), now),
            })
            .collect();
        let mut screen_states = Vec::new();
        for action in working.recent_actions().rev() {
            if seconds_between(action.at(), now) > SCREEN_STATE_SPAN_SECONDS {
                break;
            }
            if let Action::ScreenState { kind } = action.action() {
                let name = format!("{kind:?}");
                if !screen_states.contains(&name) {
                    screen_states.push(name);
                }
            }
        }
        let related = match open {
            Some(segment) if shared.related.doc_key == segment.doc_key.to_string() => {
                shared.related.memories.clone()
            }
            _ => Vec::new(),
        };
        Self {
            context,
            predicted_next: shared
                .next_actions
                .predict(project.as_deref(), now, PREDICTIONS),
            project,
            open_segment: open.map(|segment| segment.id),
            recent_actions,
            screen_states,
            related,
        }
    }

    pub(crate) fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }

    /// The pack, with what the store adds, cut to `budget_tokens`. Screen text and titles stay
    /// out without the Text scope.
    pub(crate) fn into_pack(
        self,
        store: &Store,
        preference_context: &str,
        with_text: bool,
        budget_tokens: u32,
        now: Timestamp,
    ) -> Result<ContextPack, StoreError> {
        let facts = match self.project.as_deref().and_then(project_name) {
            Some(name) => store
                .facts_about(&EntityName::new(EntityKind::Project, name), MAX_FACTS)?
                .into_iter()
                .map(|fact| PackFact {
                    trust: if TRUSTED_PREDICATES.contains(&fact.predicate.as_str()) {
                        Trust::Trusted
                    } else {
                        Trust::DerivedUntrusted
                    },
                    predicate: fact.predicate,
                    object: fact.object,
                    value: fact.value,
                    confidence: fact.confidence,
                })
                .collect(),
            None => Vec::new(),
        };
        let preferences = store
            .preferences_in(preference_context, now)?
            .into_iter()
            .map(|(action, preference)| PackPreference {
                action,
                mean: preference.mean,
                hidden: preference.hidden,
            })
            .collect();
        let screen_text = match (with_text, self.open_segment) {
            (true, Some(segment)) => store
                .latest_lines(segment, MAX_SCREEN_LINES)?
                .into_iter()
                .map(|(source, text)| PackLine {
                    trust: if source == KEY_FILE_SOURCE {
                        Trust::Trusted
                    } else {
                        Trust::UntrustedScreen
                    },
                    source,
                    text,
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut related = self.related;
        if !with_text {
            for memory in &mut related {
                memory.title.clear();
            }
        }
        let mut pack = ContextPack {
            context: self.context,
            project: self.project,
            screen_states: self.screen_states,
            predicted_next: self.predicted_next,
            recent_actions: self.recent_actions,
            facts,
            preferences,
            screen_text,
            related,
            truncated: false,
        };
        fit(&mut pack, budget_tokens);
        Ok(pack)
    }
}

/// Keeps items in the order of keeping until the budget is spent.
fn fit(pack: &mut ContextPack, budget_tokens: u32) {
    let mut left = usize::try_from(budget_tokens)
        .unwrap_or(usize::MAX)
        .saturating_mul(CHARS_PER_TOKEN);
    let mut truncated = false;
    let mut keep = |length: usize| {
        if length <= left {
            left -= length;
            true
        } else {
            truncated = true;
            false
        }
    };
    pack.screen_states.retain(|state| keep(state.len()));
    pack.predicted_next
        .retain(|next| keep(next.action.len() + 16));
    pack.recent_actions
        .retain(|action| keep(action.action.len() + 8));
    pack.facts
        .retain(|fact| keep(fact.predicate.len() + fact.object.len() + 16));
    pack.preferences
        .retain(|preference| keep(preference.action.len() + 12));
    pack.screen_text.retain(|line| keep(line.text.len() + 4));
    pack.related
        .retain(|memory| keep(memory.title.len() + memory.doc_key.len() + 16));
    pack.truncated = truncated;
}

fn project_name(root: &str) -> Option<&str> {
    root.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
}

fn seconds_between(earlier: Timestamp, later: Timestamp) -> u64 {
    u64::try_from((later.0 - earlier.0).max(0) / 1_000_000).unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn pack_with_lines(lines: usize) -> ContextPack {
        ContextPack {
            context: context_engine::WorkingMemory::default().current_context(Timestamp(0), true),
            project: None,
            screen_states: vec!["EnvMissingKeys".into()],
            predicted_next: Vec::new(),
            recent_actions: vec![PackAction {
                action: "focus(code)".into(),
                seconds_ago: 3,
            }],
            facts: Vec::new(),
            preferences: Vec::new(),
            screen_text: (0..lines)
                .map(|index| PackLine {
                    text: format!("line {index} of the editor"),
                    source: "a11y".into(),
                    trust: Trust::UntrustedScreen,
                })
                .collect(),
            related: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn a_small_budget_keeps_the_states_and_actions_and_cuts_the_text() {
        let mut pack = pack_with_lines(100);
        fit(&mut pack, 40);
        assert_eq!(pack.screen_states.len(), 1);
        assert_eq!(pack.recent_actions.len(), 1);
        assert!(pack.screen_text.len() < 100);
        assert!(pack.truncated);
    }

    #[test]
    fn a_large_budget_keeps_everything() {
        let mut pack = pack_with_lines(10);
        fit(&mut pack, 4_000);
        assert_eq!(pack.screen_text.len(), 10);
        assert!(!pack.truncated);
    }

    #[test]
    fn a_project_is_named_by_its_folder() {
        assert_eq!(project_name("/home/u/web/"), Some("web"));
    }
}
