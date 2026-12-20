use std::sync::Mutex;

use context_core::{Observation, ObservationKind, Timestamp, WindowIdent, WindowRecord};
use crownos_protocols::context::v1::client::crownos_context_manager_v1::CrownosContextManagerV1;
use crownos_protocols::context::v1::client::crownos_context_window_v1::CrownosContextWindowV1;
use wayland_client::globals::GlobalList;
use wayland_client::{Proxy, QueueHandle};

use super::{BridgeError, CompositorLink, Outlet};
use crate::window_table::WindowTable;

/// What one `crownos_context_window_v1` has said so far, until its `done`.
#[derive(Debug, Default)]
pub(super) struct WindowData {
    pub(super) pending: Mutex<WindowRecord>,
}

impl WindowData {
    pub(super) fn update(&self, change: impl FnOnce(&mut WindowRecord)) {
        if let Ok(mut record) = self.pending.lock() {
            change(&mut record);
        }
    }

    pub(super) fn snapshot(&self) -> WindowRecord {
        self.pending
            .lock()
            .map(|record| record.clone())
            .unwrap_or_default()
    }
}

pub(super) struct BridgeState {
    pub(super) manager: CrownosContextManagerV1,
    pub(super) outlet: Option<Outlet>,
    pub(super) link: CompositorLink,
    pub(super) initial_done: bool,
    pub(super) invalidated: bool,
    publishing: bool,
    closed: bool,
    pub(super) revoked: bool,
}

impl std::fmt::Debug for BridgeState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BridgeState")
            .field("windows", &self.link.with_windows(WindowTable::len))
            .field("initial_done", &self.initial_done)
            .finish_non_exhaustive()
    }
}

impl BridgeState {
    pub(super) fn bind(
        globals: &GlobalList,
        handle: &QueueHandle<Self>,
        outlet: Option<Outlet>,
        link: CompositorLink,
    ) -> Result<Self, BridgeError> {
        let manager: CrownosContextManagerV1 = globals.bind(handle, 1..=3, ())?;
        Ok(Self {
            manager,
            outlet,
            publishing: !link.single_use(),
            link,
            initial_done: false,
            invalidated: false,
            closed: false,
            revoked: false,
        })
    }

    pub(super) fn needs_snapshot(&self) -> bool {
        !self.publishing && self.link.collecting() && self.link.is_observing()
    }

    pub(super) fn begin_collection(&mut self) {
        if !self.needs_snapshot() || self.revoked {
            return;
        }
        self.publishing = true;
        let link = self.link.clone();
        link.with_windows(|table| {
            for record in table.iter() {
                self.emit(ObservationKind::WindowOpened(record.clone()));
                if self.closed {
                    return;
                }
            }
            self.emit(ObservationKind::Focus(
                table.focus().map(|record| record.ident.clone()),
            ));
        });
    }

    pub(super) fn emit(&mut self, kind: ObservationKind) {
        let Some(outlet) = &self.outlet else {
            self.invalidated |= matches!(
                kind,
                ObservationKind::Session(_)
                    | ObservationKind::Paused { .. }
                    | ObservationKind::Focus(_)
                    | ObservationKind::WindowChanged(_)
                    | ObservationKind::WindowClosed(_)
            );
            return;
        };
        if !self.publishing {
            return;
        }
        let observation = Observation::new(Timestamp::now(), kind);
        if self.link.single_use() {
            if outlet.try_send(observation).is_err() {
                self.link.set_granted(0);
                self.closed = true;
            }
        } else if outlet.send(observation).is_err() {
            self.closed = true;
        }
    }

    pub(super) const fn outlet_closed(&self) -> bool {
        self.closed
    }

    pub(super) const fn is_revoked(&self) -> bool {
        self.revoked
    }

    pub(super) fn ident_of(window: &CrownosContextWindowV1) -> Option<WindowIdent> {
        window
            .data::<WindowData>()
            .map(|data| data.snapshot().ident)
            .filter(|ident| !ident.0.is_empty())
    }

    /// A window's description is consistent: record it and tell the engine.
    pub(super) fn window_done(&mut self, window: &CrownosContextWindowV1) {
        let Some(record) = window.data::<WindowData>().map(WindowData::snapshot) else {
            return;
        };
        if record.ident.0.is_empty() {
            return;
        }
        self.link.remember_proxy(record.ident.clone(), window);
        let (known, changed) = self.link.update_windows(|windows| {
            let known = windows.get(&record.ident).is_some();
            (known, windows.upsert(record.clone()))
        });
        if !changed {
            return;
        }
        self.emit(if known {
            ObservationKind::WindowChanged(record)
        } else {
            ObservationKind::WindowOpened(record)
        });
    }

    pub(super) fn window_closed(&mut self, window: &CrownosContextWindowV1) {
        if let Some(ident) = Self::ident_of(window) {
            self.link.update_windows(|windows| windows.remove(&ident));
            self.link.forget_proxy(&ident);
            self.emit(ObservationKind::WindowClosed(ident));
        }
        window.destroy();
    }
}
