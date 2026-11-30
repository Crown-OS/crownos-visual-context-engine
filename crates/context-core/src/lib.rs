//! The vocabulary of the visual context engine: what the compositor and the collectors observe
//! ([`Observation`]), the windows those observations are about ([`WindowRecord`]), and what the
//! engine makes of them ([`Segment`], [`Episode`]). Plain data, postcard-friendly, no I/O.

mod action;
mod ids;
mod observation;
mod segment;
mod time;
mod util;
mod window;

pub use action::{
    Action, ActionKind, ActionSymbol, AgentTaskState, FileEventKind, Label, ScreenStateKind,
    SwitchVia, SymbolPair, TimedAction, Vocabulary,
};
pub use ids::{
    EntityId, EpisodeId, EventId, FactId, FrameId, MemoryKind, MemoryRef, ProjectId, SegmentId,
};
pub use observation::{
    CommandRun, FrameRecord, InputCounts, InteractionKind, Observation, ObservationKind, Origin,
    PauseOrigin, SelectionKind, SessionState, TextSource, Trigger,
};
pub use segment::{
    ActivityLabel, DocKey, Episode, EpisodeLevel, InputProfile, Segment, SegmentState,
};
pub use time::{Micros, TimeRange, Timestamp};
pub use util::bounded_join::join_within;
pub use window::{
    AppRef, ContentType, Placement, Sandbox, Sensitivity, WindowIdent, WindowRecord, WindowState,
};
