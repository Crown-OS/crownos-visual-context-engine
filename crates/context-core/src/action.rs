//! The closed action vocabulary of the next-action predictor (docs/09 §24.1). An action is a
//! small name, never raw input: it has no key identity, no text, no length and no speed (§22.3).

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::time::Timestamp;

/// The name of an app or a site. A name in a sensitive category (health, finance, religion,
/// job search) is not kept: it becomes `Sensitive`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Label {
    Named(String),
    Sensitive,
}

impl Label {
    pub fn new(name: &str, sensitive: bool) -> Self {
        if sensitive {
            Self::Sensitive
        } else {
            Self::Named(name.to_owned())
        }
    }
}

/// How the user went to another window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SwitchVia {
    AltTab,
    Overview,
    Launcher,
    Dock,
    Click,
    Keybind,
    Activation,
}

/// The screen states of docs/09 §22.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScreenStateKind {
    BuildFailed,
    MergeConflict,
    EnvMissingKeys,
    ApiKeysPage,
    LoginPage,
    TwoFactorPrompt,
    PullRequest,
    CiFailed,
    ErrorDialog,
    FormIncomplete,
    MediaPlaying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileEventKind {
    DownloadLanded,
    RenderDone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentTaskState {
    Started,
    Finished,
    TakenOver,
}

/// One user action. `command_head` and `head` are the program name, plus the subcommand for
/// programs such as `git` and `cargo` (`git commit`). They never contain arguments.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Action {
    Focus { app: Label },
    Open { doc_kind: String },
    SwitchWorkspace,
    SwitchWindow { via: SwitchVia },
    Keybind { action: String },
    Copy,
    PasteBurst,
    TypeBurst,
    RunInTerminal { command_head: String },
    CommandResult { head: String, ok: bool },
    Visit { site: Label },
    ScreenState { kind: ScreenStateKind },
    FileEvent { kind: FileEventKind },
    SujaTask { kind: String },
    AgentTask { state: AgentTaskState },
}

/// The variant of an [`Action`] without its argument: the wildcard level, such as `focus(*)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ActionKind {
    Focus,
    Open,
    SwitchWorkspace,
    SwitchWindow,
    Keybind,
    Copy,
    PasteBurst,
    TypeBurst,
    RunInTerminal,
    CommandResult,
    Visit,
    ScreenState,
    FileEvent,
    SujaTask,
    AgentTask,
}

impl ActionKind {
    pub const ALL: [Self; 15] = [
        Self::Focus,
        Self::Open,
        Self::SwitchWorkspace,
        Self::SwitchWindow,
        Self::Keybind,
        Self::Copy,
        Self::PasteBurst,
        Self::TypeBurst,
        Self::RunInTerminal,
        Self::CommandResult,
        Self::Visit,
        Self::ScreenState,
        Self::FileEvent,
        Self::SujaTask,
        Self::AgentTask,
    ];

    /// Context symbols tell the predictor what happens, but they are never shown as pills.
    pub const fn is_context_only(self) -> bool {
        matches!(
            self,
            Self::Copy | Self::PasteBurst | Self::TypeBurst | Self::ScreenState | Self::AgentTask
        )
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Open => "open",
            Self::SwitchWorkspace => "switch_workspace",
            Self::SwitchWindow => "switch_window",
            Self::Keybind => "keybind",
            Self::Copy => "copy",
            Self::PasteBurst => "paste_burst",
            Self::TypeBurst => "type_burst",
            Self::RunInTerminal => "run_in_terminal",
            Self::CommandResult => "command_result",
            Self::Visit => "visit",
            Self::ScreenState => "screen_state",
            Self::FileEvent => "file_event",
            Self::SujaTask => "suja_task",
            Self::AgentTask => "agent_task",
        }
    }
}

impl Action {
    pub const fn kind(&self) -> ActionKind {
        match self {
            Self::Focus { .. } => ActionKind::Focus,
            Self::Open { .. } => ActionKind::Open,
            Self::SwitchWorkspace => ActionKind::SwitchWorkspace,
            Self::SwitchWindow { .. } => ActionKind::SwitchWindow,
            Self::Keybind { .. } => ActionKind::Keybind,
            Self::Copy => ActionKind::Copy,
            Self::PasteBurst => ActionKind::PasteBurst,
            Self::TypeBurst => ActionKind::TypeBurst,
            Self::RunInTerminal { .. } => ActionKind::RunInTerminal,
            Self::CommandResult { .. } => ActionKind::CommandResult,
            Self::Visit { .. } => ActionKind::Visit,
            Self::ScreenState { .. } => ActionKind::ScreenState,
            Self::FileEvent { .. } => ActionKind::FileEvent,
            Self::SujaTask { .. } => ActionKind::SujaTask,
            Self::AgentTask { .. } => ActionKind::AgentTask,
        }
    }

    pub const fn is_context_only(&self) -> bool {
        self.kind().is_context_only()
    }
}

impl fmt::Display for Label {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(name) => formatter.write_str(name),
            Self::Sensitive => formatter.write_str("sensitive"),
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.kind().name();
        match self {
            Self::Focus { app } => write!(formatter, "{name}({app})"),
            Self::Visit { site } => write!(formatter, "{name}({site})"),
            Self::Open { doc_kind: argument }
            | Self::Keybind { action: argument }
            | Self::RunInTerminal {
                command_head: argument,
            }
            | Self::SujaTask { kind: argument } => write!(formatter, "{name}({argument})"),
            Self::CommandResult { head, ok } => {
                let result = if *ok { "ok" } else { "failed" };
                write!(formatter, "{name}({head}, {result})")
            }
            Self::SwitchWindow { via } => write!(formatter, "{name}({via:?})"),
            Self::ScreenState { kind } => write!(formatter, "{name}({kind:?})"),
            Self::FileEvent { kind } => write!(formatter, "{name}({kind:?})"),
            Self::AgentTask { state } => write!(formatter, "{name}({state:?})"),
            Self::SwitchWorkspace | Self::Copy | Self::PasteBurst | Self::TypeBurst => {
                formatter.write_str(name)
            }
        }
    }
}

/// An action and the second it happened. The time has 1 s resolution (§22.3 rule 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimedAction {
    action: Action,
    at: Timestamp,
}

impl TimedAction {
    const MICROS_PER_SECOND: i64 = 1_000_000;

    /// Rounds `at` down to the whole second.
    pub const fn new(action: Action, at: Timestamp) -> Self {
        let whole_second = at.0 - at.0.rem_euclid(Self::MICROS_PER_SECOND);
        Self {
            action,
            at: Timestamp(whole_second),
        }
    }

    pub const fn action(&self) -> &Action {
        &self.action
    }

    pub const fn at(&self) -> Timestamp {
        self.at
    }
}

/// The interned form of an action. Specific symbols count up from zero. Wildcard symbols are
/// `WILDCARD_BASE + kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActionSymbol(pub u16);

impl ActionSymbol {
    pub const WILDCARD_BASE: u16 = 0xFF00;

    pub const fn wildcard(kind: ActionKind) -> Self {
        Self(Self::WILDCARD_BASE + kind as u16)
    }

    pub const fn is_wildcard(self) -> bool {
        self.0 >= Self::WILDCARD_BASE
    }
}

/// The two levels of one action: `focus(firefox)` and `focus(*)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SymbolPair {
    pub specific: ActionSymbol,
    pub wildcard: ActionSymbol,
}

/// Maps actions to [`ActionSymbol`]s and back. It serialises as the list of actions in symbol
/// order, so a restored vocabulary gives the same symbols.
#[derive(Debug, Clone, Default)]
pub struct Vocabulary {
    actions: Vec<Action>,
    symbols: HashMap<Action, ActionSymbol>,
}

impl Vocabulary {
    /// The number of specific symbols. A full vocabulary interns new actions at the wildcard
    /// level only.
    pub const CAPACITY: usize = ActionSymbol::WILDCARD_BASE as usize;

    pub fn new() -> Self {
        Self::default()
    }

    /// Copies `action` only when it is new. When the vocabulary is full, `specific` is the
    /// wildcard symbol.
    pub fn intern(&mut self, action: &Action) -> SymbolPair {
        let wildcard = ActionSymbol::wildcard(action.kind());
        if let Some(&specific) = self.symbols.get(action) {
            return SymbolPair { specific, wildcard };
        }
        let Some(specific) = u16::try_from(self.actions.len())
            .ok()
            .filter(|&next| next < ActionSymbol::WILDCARD_BASE)
            .map(ActionSymbol)
        else {
            return SymbolPair {
                specific: wildcard,
                wildcard,
            };
        };
        self.actions.push(action.clone());
        self.symbols.insert(action.clone(), specific);
        SymbolPair { specific, wildcard }
    }

    pub fn lookup(&self, action: &Action) -> Option<SymbolPair> {
        let specific = *self.symbols.get(action)?;
        Some(SymbolPair {
            specific,
            wildcard: ActionSymbol::wildcard(action.kind()),
        })
    }

    /// The action of a specific symbol. A wildcard symbol has no single action.
    pub fn action(&self, symbol: ActionSymbol) -> Option<&Action> {
        self.actions.get(usize::from(symbol.0))
    }

    pub fn kind(&self, symbol: ActionSymbol) -> Option<ActionKind> {
        if symbol.is_wildcard() {
            ActionKind::ALL
                .get(usize::from(symbol.0 - ActionSymbol::WILDCARD_BASE))
                .copied()
        } else {
            self.action(symbol).map(Action::kind)
        }
    }

    pub const fn len(&self) -> usize {
        self.actions.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (ActionSymbol, &Action)> {
        (0..=u16::MAX)
            .zip(&self.actions)
            .map(|(symbol, action)| (ActionSymbol(symbol), action))
    }
}

impl Serialize for Vocabulary {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.actions.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Vocabulary {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let actions = Vec::<Action>::deserialize(deserializer)?;
        let mut vocabulary = Self::new();
        for action in &actions {
            vocabulary.intern(action);
        }
        Ok(vocabulary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus(app: &str) -> Action {
        Action::Focus {
            app: Label::new(app, false),
        }
    }

    #[test]
    fn interning_is_stable_and_has_two_levels() {
        let mut vocabulary = Vocabulary::new();
        let firefox = vocabulary.intern(&focus("firefox"));
        let zed = vocabulary.intern(&focus("zed"));
        assert_eq!(firefox.specific, ActionSymbol(0));
        assert_eq!(zed.specific, ActionSymbol(1));
        assert_eq!(firefox.wildcard, zed.wildcard);
        assert_eq!(vocabulary.intern(&focus("firefox")), firefox);
        assert_eq!(vocabulary.lookup(&focus("zed")), Some(zed));
        assert_eq!(vocabulary.action(zed.specific), Some(&focus("zed")));
        assert_eq!(vocabulary.kind(zed.wildcard), Some(ActionKind::Focus));
        assert_eq!(vocabulary.action(zed.wildcard), None);
    }

    #[test]
    fn context_only_actions_are_the_five_of_the_design() {
        let context_only: Vec<_> = ActionKind::ALL
            .into_iter()
            .filter(|kind| kind.is_context_only())
            .collect();
        assert_eq!(
            context_only,
            [
                ActionKind::Copy,
                ActionKind::PasteBurst,
                ActionKind::TypeBurst,
                ActionKind::ScreenState,
                ActionKind::AgentTask
            ]
        );
        assert!(!focus("zed").is_context_only());
    }

    #[test]
    fn sensitive_names_are_not_kept() {
        assert_eq!(Label::new("mybank.example", true), Label::Sensitive);
        let visit = Action::Visit {
            site: Label::new("mybank.example", true),
        };
        assert_eq!(visit.to_string(), "visit(sensitive)");
    }

    #[test]
    fn timed_actions_have_one_second_resolution() {
        let timed = TimedAction::new(Action::Copy, Timestamp(5_999_999));
        assert_eq!(timed.at(), Timestamp(5_000_000));
        let before_epoch = TimedAction::new(Action::Copy, Timestamp(-1));
        assert_eq!(before_epoch.at(), Timestamp(-1_000_000));
    }

    #[test]
    fn every_kind_has_its_own_wildcard() {
        let wildcards: std::collections::HashSet<_> = ActionKind::ALL
            .into_iter()
            .map(ActionSymbol::wildcard)
            .collect();
        assert_eq!(wildcards.len(), ActionKind::ALL.len());
        let vocabulary = Vocabulary::new();
        for kind in ActionKind::ALL {
            assert_eq!(vocabulary.kind(ActionSymbol::wildcard(kind)), Some(kind));
        }
    }
}
