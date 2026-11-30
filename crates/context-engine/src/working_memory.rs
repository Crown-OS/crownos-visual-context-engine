//! What is going on right now, as the API reports it.

use std::collections::VecDeque;

use context_core::{AppRef, Episode, Micros, Segment, TimedAction, Timestamp, WindowIdent};
use context_protocol::{ActivityView, CurrentContext, EpisodeGuess, FocusView};
use serde::{Deserialize, Serialize};

const RECENT_DOCUMENTS: usize = 64;
/// How far back the action ring of working memory reaches.
const RECENT_ACTIONS_SPAN: Micros = Micros::from_secs(15 * 60);

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct WorkingMemory {
    pub focus: Option<WindowIdent>,
    pub focus_app: Option<AppRef>,
    pub focus_title: String,
    pub segment: Option<Segment>,
    pub episode: Option<Episode>,
    recent_documents: VecDeque<String>,
    pub open_documents: u32,
    /// The actions of the last 15 minutes. They are in the store too, so a snapshot leaves
    /// them out.
    #[serde(skip)]
    recent_actions: VecDeque<TimedAction>,
}

impl WorkingMemory {
    pub fn note_document(&mut self, doc_key: &str) {
        if self
            .recent_documents
            .front()
            .is_some_and(|front| front == doc_key)
        {
            return;
        }
        self.recent_documents.retain(|known| known != doc_key);
        self.recent_documents.push_front(doc_key.to_owned());
        self.recent_documents.truncate(RECENT_DOCUMENTS);
    }

    pub fn note_action(&mut self, action: TimedAction) {
        let oldest_kept = action.at().0.saturating_sub(RECENT_ACTIONS_SPAN.0);
        while self
            .recent_actions
            .front()
            .is_some_and(|front| front.at().0 < oldest_kept)
        {
            self.recent_actions.pop_front();
        }
        let after = self
            .recent_actions
            .iter()
            .rposition(|known| known.at().0 <= action.at().0)
            .map_or(0, |index| index + 1);
        self.recent_actions.insert(after, action);
    }

    /// The actions of the last 15 minutes, oldest first.
    pub fn recent_actions(&self) -> impl DoubleEndedIterator<Item = &TimedAction> {
        self.recent_actions.iter()
    }

    pub fn recent_documents(&self) -> impl Iterator<Item = &str> {
        self.recent_documents.iter().map(String::as_str)
    }

    pub fn current_context(&self, now: Timestamp, observing: bool) -> CurrentContext {
        let focus = self.focus_app.as_ref().map(|app| FocusView {
            app: app.clone(),
            title: self.focus_title.clone(),
            doc_key: self
                .segment
                .as_ref()
                .map(|segment| segment.doc_key.to_string())
                .unwrap_or_default(),
            project: None,
        });
        let activity = self.segment.as_ref().map(|segment| ActivityView {
            label: segment.label,
            confidence: segment.label_confidence,
            since: segment.range.start,
        });
        let episode = self.episode.as_ref().map(|episode| EpisodeGuess {
            id: episode.id,
            title: episode.title.clone(),
            confidence: episode.confidence,
        });
        CurrentContext {
            t: now,
            focus,
            activity,
            episode,
            recent_documents: self.recent_documents.iter().take(10).cloned().collect(),
            open_documents: self.open_documents,
            observing,
        }
    }

    /// # Errors
    ///
    /// Fails only when a float is not finite.
    pub fn snapshot(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// What stays true across a restart: the recent documents. The focus and the open segment
    /// and episode come again from the compositor.
    ///
    /// # Errors
    ///
    /// Fails when the snapshot is from another version.
    pub fn restore(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let saved: Self = serde_json::from_slice(bytes)?;
        Ok(Self {
            recent_documents: saved.recent_documents,
            ..Self::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_stay_in_time_order_when_an_earlier_one_comes_late() {
        let mut memory = WorkingMemory::default();
        let at = |seconds| Timestamp::from_secs(seconds);
        memory.note_action(TimedAction::new(context_core::Action::Copy, at(10)));
        memory.note_action(TimedAction::new(context_core::Action::TypeBurst, at(30)));
        memory.note_action(TimedAction::new(
            context_core::Action::SwitchWorkspace,
            at(20),
        ));
        let times: Vec<i64> = memory
            .recent_actions()
            .map(|action| action.at().0)
            .collect();
        assert_eq!(times, [at(10).0, at(20).0, at(30).0]);
    }

    #[test]
    fn recent_documents_are_unique_and_most_recent_first() {
        let mut memory = WorkingMemory::default();
        memory.note_document("a");
        memory.note_document("b");
        memory.note_document("a");
        memory.note_document("a");
        assert_eq!(
            memory.recent_documents().collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        for i in 0..100 {
            memory.note_document(&i.to_string());
        }
        assert_eq!(memory.recent_documents().count(), RECENT_DOCUMENTS);
    }
}
