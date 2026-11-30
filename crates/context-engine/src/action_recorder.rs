//! Turns observations into the closed actions of the next-action model (docs/09 §24.1). An
//! action holds no typed text and no key: typing becomes one `type_burst` for each burst,
//! and a command becomes its head.

use context_core::{
    Action, AppRef, DocKey, Observation, ObservationKind, ScreenStateKind, Segment, SelectionKind,
    TextSource, TimedAction, WindowRecord,
};

/// Printable keys in one 2 s interval that count as typing, not as a shortcut or a correction.
const TYPING_KEYS: u32 = 12;

#[derive(Debug, Default)]
pub struct ActionRecorder {
    typing: bool,
}

impl ActionRecorder {
    /// The actions that `observation` is, given the focused window and its app.
    pub fn observe(
        &mut self,
        observation: &Observation,
        window: Option<&WindowRecord>,
        app: Option<&AppRef>,
    ) -> Vec<TimedAction> {
        let at = observation.t;
        let action = |action| vec![TimedAction::new(action, at)];
        match &observation.kind {
            ObservationKind::Focus(Some(_)) => app.map_or_else(Vec::new, |app| {
                let sensitive = window.is_some_and(|record| record.sensitivity.any());
                action(Action::Focus {
                    app: context_core::Label::new(&app.app_key, sensitive),
                })
            }),
            ObservationKind::Selection {
                kind: SelectionKind::Clipboard,
                secret: false,
                ..
            } => action(Action::Copy),
            ObservationKind::InputActivity { counts, .. } => {
                let typing = counts.text_keys >= TYPING_KEYS;
                let started = typing && !self.typing;
                self.typing = typing;
                if started {
                    action(Action::TypeBurst)
                } else {
                    Vec::new()
                }
            }
            ObservationKind::Command(run) => vec![
                TimedAction::new(
                    Action::RunInTerminal {
                        command_head: run.head.clone(),
                    },
                    at,
                ),
                TimedAction::new(
                    Action::CommandResult {
                        head: run.head.clone(),
                        ok: run.succeeded(),
                    },
                    at,
                ),
            ],
            ObservationKind::Text {
                source: TextSource::KeyFile,
                lines,
                ..
            } if lines.iter().any(|line| line.ends_with('=')) => action(Action::ScreenState {
                kind: ScreenStateKind::EnvMissingKeys,
            }),
            _ => Vec::new(),
        }
    }

    /// The action of opening a segment's document: a site for a web page, the kind of
    /// document otherwise.
    pub fn opened(segment: &Segment, sensitive: bool) -> Option<TimedAction> {
        let action = match &segment.doc_key {
            DocKey::Url(url) => Action::Visit {
                site: context_core::Label::new(host_of(url)?, sensitive),
            },
            DocKey::File(path) => Action::Open {
                doc_kind: document_kind(path),
            },
            DocKey::Directory(_) => Action::Open {
                doc_kind: "directory".to_owned(),
            },
            DocKey::Document(_) | DocKey::Title(_) => return None,
        };
        Some(TimedAction::new(action, segment.range.start))
    }
}

/// `rs` for `main.rs`, `env` for `.env` and `.env.local`, `file` for a name with no extension.
fn document_kind(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if name == ".env" || name.starts_with(".env.") {
        return "env".to_owned();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && extension.len() <= 8 => extension.to_owned(),
        _ => "file".to_owned(),
    }
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    rest.split(['/', '?', '#', ':'])
        .next()
        .filter(|host| !host.is_empty())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use context_core::{CommandRun, InputCounts, Micros, Timestamp, WindowIdent};

    use super::*;

    fn typing(keys: u32) -> Observation {
        Observation::new(
            Timestamp::from_secs(1),
            ObservationKind::InputActivity {
                window: Some(WindowIdent("w".into())),
                interval: Micros::from_secs(2),
                counts: InputCounts {
                    text_keys: keys,
                    ..InputCounts::default()
                },
            },
        )
    }

    #[test]
    fn a_burst_of_typing_is_one_action() {
        let mut recorder = ActionRecorder::default();
        assert_eq!(recorder.observe(&typing(20), None, None).len(), 1);
        assert!(recorder.observe(&typing(30), None, None).is_empty());
        assert!(recorder.observe(&typing(0), None, None).is_empty());
        assert_eq!(recorder.observe(&typing(15), None, None).len(), 1);
    }

    #[test]
    fn a_command_is_its_run_and_its_result() {
        let actions = ActionRecorder::default().observe(
            &Observation::new(
                Timestamp::from_secs(1),
                ObservationKind::Command(CommandRun {
                    head: "cargo test".into(),
                    directory: "/home/u/web".into(),
                    exit_code: 101,
                    duration: Micros::from_secs(3),
                }),
            ),
            None,
            None,
        );
        let names: Vec<String> = actions
            .iter()
            .map(|action| action.action().to_string())
            .collect();
        assert_eq!(
            names,
            [
                "run_in_terminal(cargo test)",
                "command_result(cargo test, failed)"
            ]
        );
    }

    #[test]
    fn document_kinds_come_from_the_name() {
        assert_eq!(document_kind("/home/u/web/src/main.rs"), "rs");
        assert_eq!(document_kind("/home/u/web/.env.local"), "env");
        assert_eq!(document_kind("/home/u/web/Makefile"), "file");
    }
}
