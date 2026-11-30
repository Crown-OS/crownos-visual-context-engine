//! Turns observations into the closed actions of the next-action model (docs/09 §24.1). An
//! action holds no typed text and no key: typing becomes one `type_burst` for each burst,
//! and a command becomes its head.

use context_core::{
    Action, AppRef, DocKey, InteractionKind, Micros, Observation, ObservationKind, Origin,
    ScreenStateKind, Segment, SelectionKind, SwitchVia, TextSource, TimedAction, Timestamp,
    WindowRecord,
};

/// Printable keys in one 2 s interval that count as typing, not as a shortcut or a correction.
const TYPING_KEYS: u32 = 12;
/// At its start the engine hears the state of the desktop again: the windows, the focus, the
/// key file on screen. None of that is something the user did, so the first seconds give no
/// action.
const SETTLING: Micros = Micros::from_secs(5);

#[derive(Debug, Default)]
pub struct ActionRecorder {
    typing: bool,
    /// The compositor said that the next focus change is not the user's.
    focus_from_elsewhere: bool,
    settled_at: Option<Timestamp>,
    /// The screen state last recorded since the focus last moved, so a key file read again
    /// gives no second action.
    last_screen_state: Option<ScreenStateKind>,
}

impl ActionRecorder {
    /// Whether `t` is in the first seconds after the engine started, when the desktop's state
    /// comes in again.
    pub fn is_settling(&mut self, t: Timestamp) -> bool {
        let settled_at = *self.settled_at.get_or_insert(t.plus(SETTLING));
        t.0 < settled_at.0
    }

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
            ObservationKind::Interaction {
                kind: InteractionKind::FocusChanged,
                origin,
                ..
            } => {
                self.focus_from_elsewhere = *origin != Origin::User;
                Vec::new()
            }
            ObservationKind::Interaction {
                kind,
                detail,
                origin: Origin::User,
            } => interaction_action(*kind, detail).map_or_else(Vec::new, action),
            ObservationKind::AgentTask { state, .. } => action(Action::AgentTask { state: *state }),
            ObservationKind::Focus(Some(_)) if std::mem::take(&mut self.focus_from_elsewhere) => {
                self.last_screen_state = None;
                Vec::new()
            }
            ObservationKind::Focus(Some(_)) => app.map_or_else(Vec::new, |app| {
                self.last_screen_state = None;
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
            } if lines.iter().any(|line| is_empty_key(line)) => {
                let kind = ScreenStateKind::EnvMissingKeys;
                if self.last_screen_state.replace(kind) == Some(kind) {
                    Vec::new()
                } else {
                    action(Action::ScreenState { kind })
                }
            }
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

/// A key file line with no value, as the policy writes it.
fn is_empty_key(line: &str) -> bool {
    line.ends_with('=') || line.ends_with("=<empty>")
}

/// The action of an interaction of the user. A clipboard copy comes as the selection event
/// too, so it is counted there once.
fn interaction_action(kind: InteractionKind, detail: &str) -> Option<Action> {
    match kind {
        InteractionKind::WorkspaceSwitched => Some(Action::SwitchWorkspace),
        InteractionKind::WindowSwitched => {
            switch_via(detail).map(|via| Action::SwitchWindow { via })
        }
        InteractionKind::DockActivated => Some(Action::SwitchWindow {
            via: SwitchVia::Dock,
        }),
        InteractionKind::KeybindAction if !detail.is_empty() => Some(Action::Keybind {
            action: detail.to_owned(),
        }),
        InteractionKind::OverviewOpened => Some(Action::Keybind {
            action: "overview".to_owned(),
        }),
        InteractionKind::LauncherOpened => Some(Action::Keybind {
            action: "launcher".to_owned(),
        }),
        InteractionKind::ClipboardPasted => Some(Action::PasteBurst),
        InteractionKind::KeybindAction
        | InteractionKind::WindowMovedToWorkspace
        | InteractionKind::WindowClosed
        | InteractionKind::ClipboardSet
        | InteractionKind::FocusChanged => None,
    }
}

fn switch_via(detail: &str) -> Option<SwitchVia> {
    match detail {
        "alt_tab" => Some(SwitchVia::AltTab),
        "overview" => Some(SwitchVia::Overview),
        "launcher" => Some(SwitchVia::Launcher),
        "dock" => Some(SwitchVia::Dock),
        "click" => Some(SwitchVia::Click),
        "keybind" => Some(SwitchVia::Keybind),
        "activation" => Some(SwitchVia::Activation),
        _ => None,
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
    fn the_first_seconds_after_a_start_give_no_action() {
        let mut recorder = ActionRecorder::default();
        assert!(recorder.is_settling(Timestamp::from_secs(100)));
        assert!(recorder.is_settling(Timestamp::from_secs(104)));
        assert!(!recorder.is_settling(Timestamp::from_secs(106)));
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

    fn interaction(kind: InteractionKind, detail: &str, origin: Origin) -> Observation {
        Observation::new(
            Timestamp::from_secs(1),
            ObservationKind::Interaction {
                kind,
                detail: detail.into(),
                origin,
            },
        )
    }

    #[test]
    fn interactions_of_the_user_are_actions_and_others_are_not() {
        let mut recorder = ActionRecorder::default();
        let actions = recorder.observe(
            &interaction(InteractionKind::WindowSwitched, "alt_tab", Origin::User),
            None,
            None,
        );
        assert_eq!(
            actions.first().map(|a| a.action().to_string()).as_deref(),
            Some("switch_window(AltTab)")
        );
        assert!(
            recorder
                .observe(
                    &interaction(InteractionKind::WorkspaceSwitched, "", Origin::Agent),
                    None,
                    None
                )
                .is_empty()
        );
    }

    #[test]
    fn a_focus_that_window_control_moved_is_not_the_users() {
        let mut recorder = ActionRecorder::default();
        let app = AppRef {
            app_key: "code".into(),
            app_id: "code".into(),
            name: "Code".into(),
        };
        let focus = Observation::new(
            Timestamp::from_secs(2),
            ObservationKind::Focus(Some(WindowIdent("w".into()))),
        );
        recorder.observe(
            &interaction(
                InteractionKind::FocusChanged,
                "window_control",
                Origin::WindowControl,
            ),
            None,
            None,
        );
        assert!(recorder.observe(&focus, None, Some(&app)).is_empty());
        recorder.observe(
            &interaction(InteractionKind::FocusChanged, "click", Origin::User),
            None,
            None,
        );
        assert_eq!(recorder.observe(&focus, None, Some(&app)).len(), 1);
    }

    #[test]
    fn document_kinds_come_from_the_name() {
        assert_eq!(document_kind("/home/u/web/src/main.rs"), "rs");
        assert_eq!(document_kind("/home/u/web/.env.local"), "env");
        assert_eq!(document_kind("/home/u/web/Makefile"), "file");
    }
}
