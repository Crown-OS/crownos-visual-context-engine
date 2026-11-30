//! Windows on agent workspaces. What an agent does is not what the user does, so these windows
//! open no segment, give no text and teach the memories nothing. Their window events stay in
//! the event log, which tells what each agent did.

use std::collections::BTreeSet;

use context_core::{Observation, ObservationKind, WindowIdent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Actor {
    User,
    Agent,
}

#[derive(Debug, Default)]
pub(crate) struct AgentWindows {
    known: BTreeSet<WindowIdent>,
}

impl AgentWindows {
    /// Who works in the window of `observation`. A window that an agent hands to the user, as
    /// a takeover does, is the user's from its first event on a user output.
    pub(crate) fn actor_of(&mut self, observation: &Observation) -> Actor {
        match &observation.kind {
            ObservationKind::WindowOpened(record) | ObservationKind::WindowChanged(record) => {
                if record.is_on_agent_workspace() {
                    self.known.insert(record.ident.clone());
                    Actor::Agent
                } else {
                    self.known.remove(&record.ident);
                    Actor::User
                }
            }
            ObservationKind::WindowClosed(ident) if self.known.remove(ident) => Actor::Agent,
            _ => match observation.window() {
                Some(window) if self.known.contains(window) => Actor::Agent,
                _ => Actor::User,
            },
        }
    }
}

/// What of an agent window's observation is kept: its window events, never its text, frames,
/// input or focus.
pub(crate) const fn kept_for_agent(kind: &ObservationKind) -> bool {
    matches!(
        kind,
        ObservationKind::WindowOpened(_)
            | ObservationKind::WindowChanged(_)
            | ObservationKind::WindowClosed(_)
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use context_core::{Timestamp, WindowRecord};

    use super::*;

    fn window_on(output: &str) -> Observation {
        Observation::new(
            Timestamp::from_secs(1),
            ObservationKind::WindowChanged(WindowRecord {
                ident: WindowIdent("w".into()),
                output: output.into(),
                ..WindowRecord::default()
            }),
        )
    }

    fn focus() -> Observation {
        Observation::new(
            Timestamp::from_secs(2),
            ObservationKind::Focus(Some(WindowIdent("w".into()))),
        )
    }

    #[test]
    fn a_window_on_an_agent_output_belongs_to_the_agent() {
        let mut windows = AgentWindows::default();
        assert_eq!(windows.actor_of(&window_on("AGENT-2")), Actor::Agent);
        assert_eq!(windows.actor_of(&focus()), Actor::Agent);
        assert_eq!(windows.actor_of(&window_on("HEADLESS-1")), Actor::Agent);
    }

    #[test]
    fn a_takeover_gives_the_window_to_the_user() {
        let mut windows = AgentWindows::default();
        windows.actor_of(&window_on("AGENT-1"));
        assert_eq!(windows.actor_of(&window_on("DP-1")), Actor::User);
        assert_eq!(windows.actor_of(&focus()), Actor::User);
    }

    #[test]
    fn only_window_events_of_an_agent_are_kept() {
        assert!(kept_for_agent(&window_on("AGENT-1").kind));
        assert!(!kept_for_agent(&focus().kind));
    }
}
