//! The next-action model in the daemon: each user action goes to the store and to the
//! predictor, and the predictor answers `predict_next` from memory.

use context_core::{Action, Micros, ProjectId, TimedAction, Timestamp};
use context_predict::{PredictionContext, Predictor, PredictorConfig};
use context_protocol::PredictedAction;

/// A gap this long between two actions starts a new session.
const SESSION_GAP: Micros = Micros::from_secs(20 * 60);
/// Local time minus UTC. CrownOS keeps the clock in UTC and the engine has no time zone yet.
pub(crate) const UTC_OFFSET: Micros = Micros::ZERO;

#[derive(Debug)]
pub(crate) struct NextActions {
    predictor: Predictor,
    last_action: Option<Timestamp>,
}

impl Default for NextActions {
    fn default() -> Self {
        Self::new(Predictor::new(PredictorConfig::default()))
    }
}

impl NextActions {
    pub(crate) const fn new(predictor: Predictor) -> Self {
        Self {
            predictor,
            last_action: None,
        }
    }

    pub(crate) fn learn(&mut self, action: &TimedAction, project: Option<&str>) {
        let session_start = self
            .last_action
            .is_none_or(|last| action.at().0 - last.0 >= SESSION_GAP.0);
        self.last_action = Some(action.at());
        let context = PredictionContext {
            project: project.map(project_id),
            at: action.at(),
            utc_offset: UTC_OFFSET,
            session_start,
        };
        self.predictor.observe(action, &context);
    }

    pub(crate) fn predict(
        &self,
        project: Option<&str>,
        now: Timestamp,
        count: usize,
    ) -> Vec<PredictedAction> {
        let session_start = self
            .last_action
            .is_none_or(|last| now.0 - last.0 >= SESSION_GAP.0);
        let context = PredictionContext {
            project: project.map(project_id),
            at: now,
            utc_offset: UTC_OFFSET,
            session_start,
        };
        self.predictor
            .predict(&context, count)
            .into_iter()
            .map(|prediction| PredictedAction {
                action: prediction.action.to_string(),
                kind: prediction.action.kind().name().to_owned(),
                probability: prediction.probability,
                source: format!("{:?}", prediction.source).to_lowercase(),
            })
            .collect()
    }

    pub(crate) const fn predictor(&self) -> &Predictor {
        &self.predictor
    }

    pub(crate) const fn predictor_mut(&mut self) -> &mut Predictor {
        &mut self.predictor
    }
}

/// The predictor keys a project by a number: FNV-1a over its root path, stable across runs.
pub(crate) fn project_id(root: &str) -> ProjectId {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in root.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    ProjectId(hash)
}

/// The stored form of an action, which the miner reads back.
pub(crate) fn stored_action(action: &Action) -> String {
    serde_json::to_string(action).unwrap_or_else(|_| action.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn at(seconds: i64, action: Action) -> TimedAction {
        TimedAction::new(action, Timestamp::from_secs(seconds))
    }

    #[test]
    fn a_routine_seen_a_few_times_is_predicted() {
        let mut next = NextActions::default();
        let commit = Action::RunInTerminal {
            command_head: "git commit".into(),
        };
        let push = Action::RunInTerminal {
            command_head: "git push".into(),
        };
        for round in 0..6 {
            next.learn(&at(round * 100, commit.clone()), Some("/home/u/web"));
            next.learn(&at(round * 100 + 5, push.clone()), Some("/home/u/web"));
            next.learn(
                &at(
                    round * 100 + 10,
                    Action::Focus {
                        app: context_core::Label::Named("firefox".into()),
                    },
                ),
                Some("/home/u/web"),
            );
        }
        next.learn(&at(700, commit), Some("/home/u/web"));
        let predicted = next.predict(Some("/home/u/web"), Timestamp::from_secs(701), 3);
        assert_eq!(
            predicted.first().map(|next| next.action.as_str()),
            Some("run_in_terminal(git push)")
        );
    }

    #[test]
    fn a_project_id_is_stable() {
        assert_eq!(project_id("/home/u/web"), project_id("/home/u/web"));
        assert_ne!(project_id("/home/u/web"), project_id("/home/u/api"));
    }
}
