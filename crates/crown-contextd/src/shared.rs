//! What the pipeline thread and the API share.

use context_engine::Engine;
use context_protocol::CaptureState;

use crate::local_sensitivity::LocalSensitivity;
use crate::prediction::NextActions;
use crate::retrieval::RelatedCache;

#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) generation: u64,
    pub(crate) discard_through: Option<context_core::Timestamp>,
    pub(crate) engine: Engine,
    pub(crate) enabled: bool,
    pub(crate) paused: bool,
    pub(crate) pause_reason: Option<String>,
    /// Counts pauses and resumes, so the timer of a replaced pause ends nothing.
    pub(crate) pause_generation: u64,
    pub(crate) observations_seen: u64,
    pub(crate) observations_dropped: u64,
    /// Windows the engine itself holds as sensitive, for capture and the a11y collector alike.
    pub(crate) locally_sensitive: LocalSensitivity,
    pub(crate) next_actions: NextActions,
    pub(crate) related: RelatedCache,
}

impl Shared {
    pub(crate) fn new(enabled: bool) -> Self {
        Self::resumed(Engine::default(), NextActions::default(), enabled)
    }

    pub(crate) fn resumed(engine: Engine, next_actions: NextActions, enabled: bool) -> Self {
        Self {
            generation: 0,
            discard_through: None,
            engine,
            enabled,
            paused: false,
            pause_reason: None,
            pause_generation: 0,
            observations_seen: 0,
            observations_dropped: 0,
            locally_sensitive: LocalSensitivity::default(),
            next_actions,
            related: RelatedCache::default(),
        }
    }

    pub(crate) fn discard_history(&mut self) {
        self.generation += 1;
        self.discard_through = Some(context_core::Timestamp::now());
        self.engine.discard_history();
        self.next_actions = NextActions::default();
        self.related = RelatedCache::default();
    }

    pub(crate) const fn capture_state(&self) -> CaptureState {
        if self.paused || !self.enabled {
            CaptureState::Paused
        } else if self.engine.is_observing() {
            CaptureState::Observing
        } else {
            CaptureState::Degraded
        }
    }
}
