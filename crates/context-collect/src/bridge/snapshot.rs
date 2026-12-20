use context_core::WindowRecord;
use wayland_client::{Connection, EventQueue, Proxy, globals::registry_queue_init};

use super::{BridgeError, BridgeState, CompositorLink, connect_identifiable};

/// A short-lived compositor connection. No observation enters the history pipeline.
pub struct FocusedRead {
    queue: EventQueue<BridgeState>,
    state: BridgeState,
    window: WindowRecord,
}

impl FocusedRead {
    /// # Errors
    /// Refuses older protocols without explicit scopes, missing focus and private sessions.
    pub fn open() -> Result<Self, BridgeError> {
        let (connection, globals, mut queue) = connect_identifiable(None, || {
            let connection = Connection::connect_to_env()?;
            let (globals, queue) = registry_queue_init::<BridgeState>(&connection)?;
            Ok::<_, BridgeError>((connection, globals, queue))
        })?;
        let link = CompositorLink::default();
        let mut state = BridgeState::bind(&globals, &queue.handle(), None, link.clone())?;
        link.attach(connection);
        queue.roundtrip(&mut state)?;
        if state.manager.version() < 2
            || !state.initial_done
            || state.is_revoked()
            || !link.grants_text()
            || !link.is_observing()
        {
            return Err(BridgeError::Revoked);
        }
        let window = link
            .with_windows(|windows| windows.focus().cloned())
            .ok_or(BridgeError::Revoked)?;
        state.invalidated = false;
        Ok(Self {
            queue,
            state,
            window,
        })
    }

    pub const fn window(&self) -> &WindowRecord {
        &self.window
    }

    /// Drain pending mutations even when focus moved away and back.
    pub fn still_current(&mut self) -> bool {
        self.queue.roundtrip(&mut self.state).is_ok()
            && !self.state.invalidated
            && !self.state.is_revoked()
            && self.state.link.grants_text()
            && self.state.link.is_observing()
            && self
                .state
                .link
                .with_windows(|windows| windows.focus() == Some(&self.window))
    }

    pub(crate) const fn link(&self) -> &CompositorLink {
        &self.state.link
    }
}

impl std::fmt::Debug for FocusedRead {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FocusedRead")
            .finish_non_exhaustive()
    }
}
