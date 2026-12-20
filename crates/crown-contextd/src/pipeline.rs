//! The observation thread: policy, engine, store, and the events the API pushes.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use context_capture::{CaptureHold, CaptureScheduler, CaptureService, CaptureTarget};
use context_collect::CompositorLink;
use context_collect::a11y::RecentReadings;
use context_collect::apps::AppResolver;
use context_core::{
    Observation, ObservationKind, SessionState, TextSource, Timestamp, WindowIdent, WindowRecord,
};
use context_engine::{EngineEvent, SegmentEvent};
use context_policy::{Policy, clean_secret_lines, find_secrets, redact_secrets};
use context_protocol::{CurrentContext, SegmentView};
use context_store::{ActionRow, Write, WriteHandle};
use tokio::sync::mpsc::UnboundedSender;

use crate::agent_windows::{Actor, AgentWindows, kept_for_agent};
use crate::capture;
use crate::capture_output::CaptureOutput;
use crate::key_names::KeyNames;
use crate::prediction::stored_action;
use crate::retention::Retention;
use crate::retrieval::RetrievalHandle;
use crate::shared::Shared;
use crate::text_gate::may_read_window;
use crate::vault_redaction::VaultRedaction;

/// `ContextChanged` goes out at most this often.
const CONTEXT_INTERVAL: Duration = Duration::from_millis(250);
const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(60);
const PREDICTOR_SNAPSHOT_INTERVAL: Duration = Duration::from_secs(10 * 60);
const IDLE_TICK: Duration = Duration::from_secs(5);
/// How long a stop waits for the pipeline thread.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// What the API pushes to subscribers.
#[derive(Debug)]
pub(crate) enum Outgoing {
    Context(u64, CurrentContext),
    Segment(u64, SegmentView),
    Action(u64, String),
    /// `context_access.ron` changed: callers whose grant is gone are dropped.
    GrantsChanged,
    /// The user answered the first-use question for `key`, or nobody did.
    Answered {
        key: crownos_config::schema::AppKey,
        answer: Option<crate::access::AccessAnswer>,
    },
}

impl Outgoing {
    pub(crate) fn current(&self, shared: &Mutex<Shared>) -> bool {
        match self {
            Self::Context(version, _) | Self::Action(version, _) | Self::Segment(version, _) => {
                shared.lock().is_ok_and(|live| live.generation == *version)
            }
            _ => true,
        }
    }
}

pub(crate) struct Pipeline {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Pipeline {
    /// Waits until the observation channel closes and every observation in it is handled.
    #[cfg(test)]
    pub(crate) fn drain(mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    pub(crate) fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && !context_core::join_within(thread, STOP_WAIT)
        {
            tracing::warn!(waited = ?STOP_WAIT, "the pipeline thread did not stop; leaving it");
        }
    }
}

/// What the pipeline captures with: the capture service, the a11y readings it asks for when it
/// requests a capture, so a reading is often there by the time the frame comes, and the
/// captures whose reading did not come.
pub(crate) struct Capturing {
    pub(crate) service: Arc<CaptureService>,
    pub(crate) readings: RecentReadings,
    pub(crate) missed_readings: Receiver<capture::MissedReading>,
}

/// The threads that the pipeline hands work to, when they run.
#[derive(Default)]
pub(crate) struct Services {
    pub(crate) capturing: Option<Capturing>,
    pub(crate) retrieval: Option<RetrievalHandle>,
}

pub(crate) fn spawn(
    observations: Receiver<Observation>,
    policy: Arc<Policy>,
    writes: WriteHandle,
    shared: Arc<Mutex<Shared>>,
    events: UnboundedSender<Outgoing>,
    link: CompositorLink,
    services: Services,
) -> Result<Pipeline> {
    let Services {
        capturing,
        retrieval,
    } = services;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("context-pipeline".to_owned())
        .spawn({
            let stop = Arc::clone(&stop);
            move || {
                let mut worker = Worker {
                    policy,
                    writes,
                    shared,
                    events,
                    link,
                    apps: AppResolver::default(),
                    last_context: None,
                    pending_context: None,
                    generation: 0,
                    last_snapshot: Instant::now(),
                    capturing,
                    scheduler: CaptureScheduler::default(),
                    capture_output: CaptureOutput::default(),
                    retention: Retention::default(),
                    agent_windows: AgentWindows::default(),
                    retrieval,
                    key_names: KeyNames::default(),
                    vault: VaultRedaction::default(),
                    follow_ups: VecDeque::new(),
                    actions_since_snapshot: 0,
                    last_predictor_snapshot: Instant::now(),
                };
                worker.run(&observations, &stop);
            }
        })?;
    Ok(Pipeline {
        stop,
        thread: Some(thread),
    })
}

struct Worker {
    policy: Arc<Policy>,
    writes: WriteHandle,
    shared: Arc<Mutex<Shared>>,
    events: UnboundedSender<Outgoing>,
    link: CompositorLink,
    apps: AppResolver,
    last_context: Option<Instant>,
    pending_context: Option<CurrentContext>,
    generation: u64,
    last_snapshot: Instant,
    capturing: Option<Capturing>,
    scheduler: CaptureScheduler,
    capture_output: CaptureOutput,
    retention: Retention,
    agent_windows: AgentWindows,
    retrieval: Option<RetrievalHandle>,
    key_names: KeyNames,
    vault: VaultRedaction,
    actions_since_snapshot: u32,
    last_predictor_snapshot: Instant,
    /// Observations the pipeline makes itself while it handles one, handled after it.
    follow_ups: VecDeque<Observation>,
}

impl Worker {
    fn run(&mut self, observations: &Receiver<Observation>, stop: &AtomicBool) {
        while !stop.load(Ordering::Relaxed) {
            match observations.recv_timeout(self.wait_for_next()) {
                Ok(observation) => {
                    self.observe(observation);
                    while let Some(follow_up) = self.follow_ups.pop_front() {
                        self.observe(follow_up);
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.idle(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.retry_missed_readings();
            self.capture_when_due();
            self.retention
                .prune_when_due(self.policy.retention_days(), &self.writes);
            self.flush_context(false);
        }
        self.flush_context(true);
        self.snapshot();
    }

    fn synchronize(&mut self, shared: &Shared) {
        if self.generation == shared.generation {
            return;
        }
        self.generation = shared.generation;
        self.scheduler.clear();
        self.capture_output.clear();
        self.pending_context = None;
        self.follow_ups.clear();
        self.key_names = KeyNames::default();
        self.actions_since_snapshot = 0;
        if let Some(capture) = &self.capturing {
            capture.service.end_session();
            for _ in capture.missed_readings.try_iter() {}
        }
    }

    fn observe(&mut self, observation: Observation) {
        let observation = self.without_vault_values(without_secrets_in_title(observation));
        let secret_window = window_with_secret(&observation).cloned();
        let shared = Arc::clone(&self.shared);
        let Ok(mut shared) = shared.lock() else {
            return;
        };
        self.synchronize(&shared);
        shared.observations_seen += 1;
        if shared
            .discard_through
            .is_some_and(|cutoff| observation.t <= cutoff)
            && !matches!(
                observation.kind,
                ObservationKind::Paused { .. }
                    | ObservationKind::Session(_)
                    | ObservationKind::WindowClosed(_)
            )
        {
            shared.observations_dropped += 1;
            return;
        }
        let observation = match secret_window {
            None => observation,
            Some(window) => {
                self.hold_secret_window(&mut shared, &window);
                let title = shared
                    .engine
                    .window(&window)
                    .map(|record| record.title.clone())
                    .unwrap_or_default();
                let Some(cleaned) = keep_without_secrets(observation, &title) else {
                    shared.observations_dropped += 1;
                    return;
                };
                cleaned
            }
        };
        if shared.paused && !matches!(observation.kind, ObservationKind::Paused { .. }) {
            shared.observations_dropped += 1;
            return;
        }
        let Some(observation) = self.admit(&shared, observation) else {
            shared.observations_dropped += 1;
            return;
        };
        if self.agent_windows.actor_of(&observation) == Actor::Agent {
            self.observe_agent_window(&mut shared, &observation);
            return;
        }
        if let ObservationKind::WindowOpened(record) | ObservationKind::WindowChanged(record) =
            &observation.kind
        {
            let app = self.apps.resolve(&record.app_id, record.pid);
            let _ = self.writes.send(Write::App {
                app_key: app.app_key.clone(),
                app_id: app.app_id.clone(),
                name: app.name.clone(),
            });
            shared.engine.set_app(&record.ident, app);
        }
        if let ObservationKind::WindowClosed(ident) = &observation.kind
            && let Some(record) = shared.engine.window(ident)
        {
            self.apps.forget_pid(record.pid);
        }
        let app_key = observation
            .window()
            .and_then(|ident| shared.engine.app_of(ident))
            .map(|app| app.app_key);
        if persisted(&observation.kind) {
            let _ = self.writes.send(Write::Event {
                observation: observation.clone(),
                app_key,
                t_end: observation.t,
            });
        }
        for event in shared.engine.ingest(&observation) {
            self.handle(&mut shared, event);
        }
        self.read_key_names(&shared, &observation);
        if let ObservationKind::WindowClosed(window) = &observation.kind {
            self.capture_output.forget_window(window);
        }
        self.capture_output.take(&observation);
        self.write_capture_output(&shared);
        self.follow_capture_gates(&observation.kind);
        if self.last_snapshot.elapsed() >= SNAPSHOT_INTERVAL {
            if let Ok(snapshot) = shared.engine.working_memory().snapshot() {
                let _ = self.writes.send(Write::WorkingMemory {
                    snapshot,
                    t: Timestamp::now(),
                });
            }
            self.last_snapshot = Instant::now();
        }
        if self.actions_since_snapshot > 0
            && self.last_predictor_snapshot.elapsed() >= PREDICTOR_SNAPSHOT_INTERVAL
        {
            self.save_predictor(&shared);
        }
    }

    /// Values that the vault knows, replaced in text and titles before anything else sees them.
    fn without_vault_values(&mut self, mut observation: Observation) -> Observation {
        match &mut observation.kind {
            ObservationKind::Text { lines, .. } => self.vault.redact(lines),
            ObservationKind::WindowOpened(record) | ObservationKind::WindowChanged(record) => {
                let mut title = [std::mem::take(&mut record.title)];
                self.vault.redact(&mut title);
                let [title] = title;
                record.title = title;
            }
            _ => {}
        }
        observation
    }

    /// Reads the names of the key file that the focused window shows, as a follow-up text.
    /// Each focus reads again, because the segment that the focus opens needs the names too.
    fn read_key_names(&mut self, shared: &Shared, observation: &Observation) {
        let window = match &observation.kind {
            ObservationKind::Focus(Some(window)) => {
                self.key_names.forget_last_read();
                window
            }
            ObservationKind::WindowChanged(record) => &record.ident,
            _ => return,
        };
        if shared.engine.working_memory().focus.as_ref() != Some(window) {
            return;
        }
        let Some(lines) = shared
            .engine
            .window(window)
            .and_then(|record| self.key_names.read_for(record))
        else {
            return;
        };
        self.follow_ups.push_back(Observation::new(
            observation.t,
            ObservationKind::Text {
                window: window.clone(),
                source: TextSource::KeyFile,
                url: None,
                lines,
            },
        ));
    }

    /// Keeps the window events of an agent's window, and closes the user's segment of a window
    /// that moved to an agent workspace.
    fn observe_agent_window(&mut self, shared: &mut Shared, observation: &Observation) {
        if !kept_for_agent(&observation.kind) {
            return;
        }
        let app_key = match &observation.kind {
            ObservationKind::WindowOpened(record) | ObservationKind::WindowChanged(record) => {
                let app = self.apps.resolve(&record.app_id, record.pid);
                let _ = self.writes.send(Write::App {
                    app_key: app.app_key.clone(),
                    app_id: app.app_id.clone(),
                    name: app.name.clone(),
                });
                Some(app.app_key)
            }
            _ => None,
        };
        let _ = self.writes.send(Write::Event {
            observation: observation.clone(),
            app_key,
            t_end: observation.t,
        });
        if let Some(window) = observation.window()
            && shared.engine.window(window).is_some()
        {
            let handed_to_agent =
                Observation::new(observation.t, ObservationKind::WindowClosed(window.clone()));
            for event in shared.engine.ingest(&handed_to_agent) {
                self.handle(shared, event);
            }
            self.capture_output.forget_window(window);
        }
    }

    /// The policy's say: whole observations dropped for excluded windows, text stripped for
    /// sensitive ones.
    fn admit(&self, shared: &Shared, observation: Observation) -> Option<Observation> {
        let verdict = |record: &WindowRecord| self.policy.judge(record);
        match &observation.kind {
            ObservationKind::WindowOpened(record) | ObservationKind::WindowChanged(record) => {
                verdict(record).allows_metadata().then_some(observation)
            }
            ObservationKind::Text { window, .. }
            | ObservationKind::Frame(context_core::FrameRecord { window, .. }) => {
                let allowed = shared
                    .engine
                    .window(window)
                    .is_some_and(|record| verdict(record).allows_text());
                allowed.then_some(observation)
            }
            ObservationKind::Focus(Some(window))
            | ObservationKind::InputActivity {
                window: Some(window),
                ..
            } => {
                let known = shared.engine.window(window).is_some();
                known.then_some(observation)
            }
            _ => Some(observation),
        }
    }

    fn handle(&mut self, shared: &mut Shared, event: EngineEvent) {
        match event {
            EngineEvent::Segment(SegmentEvent::Opened(segment)) => {
                if let Some(retrieval) = &self.retrieval {
                    retrieval.relate(&segment, self.generation);
                }
                let _ = self.writes.send(Write::Segment(Box::new(segment)));
            }
            EngineEvent::Segment(SegmentEvent::Extended(segment)) => {
                let _ = self.writes.send(Write::Segment(Box::new(segment)));
            }
            EngineEvent::Segment(SegmentEvent::Closed(segment)) => {
                let view = SegmentView::from(&segment);
                let _ = self.writes.send(Write::Segment(Box::new(segment.clone())));
                if let Some(retrieval) = &self.retrieval {
                    retrieval.embed(segment.id);
                }
                let _ = self.writes.send(Write::Learn(Box::new(segment)));
                let _ = self.events.send(Outgoing::Segment(self.generation, view));
            }
            EngineEvent::Segment(SegmentEvent::Transition { .. }) => {}
            EngineEvent::Episode(
                context_engine::EpisodeEvent::Opened(episode)
                | context_engine::EpisodeEvent::Updated(episode)
                | context_engine::EpisodeEvent::Closed(episode),
            ) => {
                let _ = self.writes.send(Write::Episode(Box::new(episode)));
            }
            EngineEvent::Capture(due) => {
                if self.capturing.is_some() {
                    self.scheduler.request(due.trigger, due.window, due.at);
                }
            }
            EngineEvent::ContextChanged(context) => self.pending_context = Some(context),
            EngineEvent::Action(action) => {
                let working = shared.engine.working_memory();
                let project = working
                    .segment
                    .as_ref()
                    .and_then(|segment| segment.cwd.clone());
                let app_key = working.focus_app.as_ref().map(|app| app.app_key.clone());
                let _ = self.writes.send(Write::Action {
                    row: ActionRow {
                        t: action.at(),
                        action: stored_action(action.action()),
                        project: project.clone(),
                    },
                    app_key,
                });
                shared.next_actions.learn(&action, project.as_deref());
                let _ = self.events.send(Outgoing::Action(
                    self.generation,
                    action.action().to_string(),
                ));
                self.actions_since_snapshot += 1;
            }
        }
    }

    fn wait_for_next(&self) -> Duration {
        self.scheduler.next_due().map_or(IDLE_TICK, |due| {
            let wait = due.since(Timestamp::now());
            Duration::from_micros(u64::try_from(wait.0).unwrap_or(0)).min(IDLE_TICK)
        })
    }

    /// Takes the capture that is due, if every gate still passes now.
    fn capture_when_due(&mut self) {
        let Some(capturing) = &self.capturing else {
            return;
        };
        let Some((trigger, window)) = self.scheduler.take_due(Timestamp::now()) else {
            return;
        };
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        shared.locally_sensitive.forget_expired();
        let target = capture::target(&shared, &self.link, &self.policy, trigger, window.as_ref());
        match target {
            Some(target) => {
                if let Some(record) = shared.engine.window(&target.window) {
                    capturing.readings.request(record);
                }
                capturing.service.capture(target);
            }
            None => tracing::debug!(?trigger, "a capture was due but a gate refused it"),
        }
    }

    /// Captures each window whose reading did not come once more, with OCR, when every gate
    /// still passes. That capture never asks for another one.
    fn retry_missed_readings(&self) {
        let Some(capturing) = &self.capturing else {
            return;
        };
        let missed: Vec<capture::MissedReading> = capturing.missed_readings.try_iter().collect();
        if missed.is_empty() {
            return;
        }
        let Ok(shared) = self.shared.lock() else {
            return;
        };
        for (trigger, window) in missed {
            if let Some(target) =
                capture::target(&shared, &self.link, &self.policy, trigger, Some(&window))
            {
                capturing.service.capture(CaptureTarget {
                    ocr_without_reading: true,
                    ..target
                });
            }
        }
    }

    /// Writes the capture output whose segment is open, when the content gate still passes for
    /// its window: the gates can change between the capture and the store.
    fn write_capture_output(&mut self, shared: &Shared) {
        let still_allowed = |window: &WindowIdent| {
            shared
                .engine
                .window(window)
                .is_some_and(|record| may_read_window(shared, &self.link, &self.policy, record))
        };
        for write in self
            .capture_output
            .ready_writes(&shared.engine, still_allowed)
        {
            let _ = self.writes.send(write);
        }
    }

    /// A focus change ends the capture session of the old window. A pause or a lock holds all
    /// captures, drops the queued frames and the output that waits for a segment.
    fn follow_capture_gates(&mut self, kind: &ObservationKind) {
        let Some(Capturing { service, .. }) = &self.capturing else {
            return;
        };
        match kind {
            ObservationKind::Focus(_) => service.end_session(),
            ObservationKind::Paused { paused: true, .. } => {
                service.suspend(CaptureHold::Paused, Duration::ZERO);
            }
            ObservationKind::Paused { paused: false, .. } => service.resume(CaptureHold::Paused),
            ObservationKind::Session(SessionState::Locked) => {
                service.suspend(CaptureHold::Locked, Duration::ZERO);
            }
            ObservationKind::Session(SessionState::Active | SessionState::Idle) => {
                service.resume(CaptureHold::Locked);
            }
            _ => return,
        }
        if matches!(
            kind,
            ObservationKind::Paused { paused: true, .. }
                | ObservationKind::Session(SessionState::Locked)
        ) {
            self.scheduler.clear();
            self.capture_output.clear();
        }
    }

    /// Drops the waiting output of a window that showed a secret, and flags it at the
    /// compositor and in the engine.
    fn hold_secret_window(&mut self, shared: &mut Shared, window: &WindowIdent) {
        self.capture_output.forget_window(window);
        let flagged = capture::flag_secret(&self.link, window);
        if !flagged {
            tracing::info!("the compositor did not take the flag; the engine holds the window");
        }
        shared
            .locally_sensitive
            .mark(window, capture::SECRET_FLAG_DURATION);
    }

    fn idle(&mut self) {
        let now = Timestamp::now();
        let shared = Arc::clone(&self.shared);
        let Ok(mut shared) = shared.lock() else {
            return;
        };
        self.synchronize(&shared);
        if shared.engine.is_observing() {
            for event in shared.engine.tick(now) {
                self.handle(&mut shared, event);
            }
        }
        self.write_capture_output(&shared);
    }

    fn flush_context(&mut self, force: bool) {
        let due = self
            .last_context
            .is_none_or(|last| last.elapsed() >= CONTEXT_INTERVAL);
        if (due || force)
            && let Some(context) = self.pending_context.take()
        {
            let _ = self
                .events
                .send(Outgoing::Context(self.generation, context));
            self.last_context = Some(Instant::now());
        }
    }

    fn snapshot(&mut self) {
        let shared = Arc::clone(&self.shared);
        let Ok(shared) = shared.lock() else {
            return;
        };
        if let Ok(snapshot) = shared.engine.working_memory().snapshot() {
            let _ = self.writes.send(Write::WorkingMemory {
                snapshot,
                t: Timestamp::now(),
            });
        }
        if self.actions_since_snapshot > 0 {
            self.save_predictor(&shared);
        }
    }

    /// The predictor's snapshot is a few megabytes when full, so it is saved at most every
    /// few minutes, and only when it learned something.
    fn save_predictor(&mut self, shared: &Shared) {
        match shared.next_actions.predictor().snapshot() {
            Ok(snapshot) => {
                let _ = self.writes.send(Write::Predictor {
                    snapshot,
                    t: Timestamp::now(),
                });
            }
            Err(error) => tracing::warn!(%error, "the predictor was not saved"),
        }
        self.actions_since_snapshot = 0;
        self.last_predictor_snapshot = Instant::now();
    }
}

/// A terminal shows its command line in the title, so a token typed in a command reaches the
/// title. The value goes; the rest of the title stays.
fn without_secrets_in_title(mut observation: Observation) -> Observation {
    if let ObservationKind::WindowOpened(record) | ObservationKind::WindowChanged(record) =
        &mut observation.kind
        && let std::borrow::Cow::Owned(title) = redact_secrets(&record.title)
    {
        record.title = title;
    }
    observation
}

/// The window of text with a secret in it, from any source, or of a capture that saw one. Scanned
/// before the shared state is locked, so the API never waits on the scan.
fn window_with_secret(observation: &Observation) -> Option<&WindowIdent> {
    match &observation.kind {
        ObservationKind::Text {
            window, lines, url, ..
        } if shows_secret(lines, url.as_deref()) => Some(window),
        ObservationKind::Frame(frame) if frame.secret_seen => Some(&frame.window),
        _ => None,
    }
}

/// What may stay of an observation that showed a secret: of text, the lines with each value
/// replaced, or only the names of its assignments in a window of a secret file, and the URL
/// without its secret; of anything else, nothing.
fn keep_without_secrets(observation: Observation, title: &str) -> Option<Observation> {
    let Observation { t, kind } = observation;
    let ObservationKind::Text {
        window,
        source,
        lines,
        url,
    } = kind
    else {
        return None;
    };
    let lines = clean_secret_lines(&lines, title);
    (!lines.is_empty()).then(|| {
        Observation::new(
            t,
            ObservationKind::Text {
                window,
                source,
                url: url.map(|url| redact_secrets(&url).into_owned()),
                lines,
            },
        )
    })
}

fn shows_secret(lines: &[String], url: Option<&str>) -> bool {
    !find_secrets(&lines.join("\n")).is_empty()
        || url.is_some_and(|url| !find_secrets(url).is_empty())
}

/// Input buckets live on in their segment's profile, text and frames in their own tables, and a
/// copy the source marked secret nowhere; everything else is an event row.
const fn persisted(kind: &ObservationKind) -> bool {
    !matches!(
        kind,
        ObservationKind::InputActivity { .. }
            | ObservationKind::Text { .. }
            | ObservationKind::Frame(_)
            | ObservationKind::Selection { secret: true, .. }
    )
}
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    #[test]
    fn a_secret_in_a_window_title_is_replaced_and_the_rest_stays() {
        let record = WindowRecord {
            title: "export GITHUB_TOKEN=ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij - kitty".into(),
            ..WindowRecord::default()
        };
        let observation = without_secrets_in_title(Observation::new(
            Timestamp::from_secs(1),
            ObservationKind::WindowChanged(record),
        ));
        let ObservationKind::WindowChanged(record) = observation.kind else {
            panic!("the kind changed");
        };
        assert_eq!(record.title, "export GITHUB_TOKEN=<secret> - kitty");
    }

    use context_core::WindowIdent;
    use context_policy::VisualContext;
    use context_store::{Store, Writer};

    use super::*;

    const AWS_KEY: &str = "export AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE";
    const JWT_URL: &str = "https://example.org/callback?token=eyJhbGciOiJIUzI1NiJ9.\
        eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r_wW1gFWFOEjXk";

    fn text(lines: &[&str], url: Option<&str>) -> Observation {
        Observation::new(
            Timestamp::now(),
            ObservationKind::Text {
                window: WindowIdent("w".into()),
                source: TextSource::Accessibility,
                url: url.map(str::to_owned),
                lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            },
        )
    }

    #[test]
    fn secret_text_keeps_its_lines_without_the_values() {
        let kept = keep_without_secrets(
            text(&[AWS_KEY, "plain notes"], Some(JWT_URL)),
            "notes - Kate",
        )
        .unwrap();
        let ObservationKind::Text { lines, url, .. } = kept.kind else {
            panic!("text stays text");
        };
        assert_eq!(
            lines,
            vec!["export AWS_ACCESS_KEY_ID=<secret>", "plain notes"]
        );
        assert!(url.is_some_and(|url| find_secrets(&url).is_empty()));
    }

    #[test]
    fn a_secret_file_keeps_only_the_names() {
        let kept = keep_without_secrets(
            text(&[AWS_KEY, "plain notes"], Some(JWT_URL)),
            ".env - app - Visual Studio Code",
        )
        .unwrap();
        let ObservationKind::Text { lines, .. } = kept.kind else {
            panic!("text stays text");
        };
        assert_eq!(lines, vec!["AWS_ACCESS_KEY_ID=<secret>"]);
    }

    #[test]
    fn secrets_are_found_in_lines_and_in_the_url() {
        let lines = |lines: &[&str]| {
            lines
                .iter()
                .map(|line| (*line).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(shows_secret(&lines(&[AWS_KEY]), None));
        assert!(shows_secret(&lines(&["plain"]), Some(JWT_URL)));
        assert!(!shows_secret(
            &lines(&["plain notes"]),
            Some("https://example.org/")
        ));
    }

    fn worker_with(shared: &Arc<Mutex<Shared>>, writer: &Writer) -> Worker {
        let section = VisualContext {
            enabled: true,
            ..VisualContext::default()
        };
        let (events, _outbox) = tokio::sync::mpsc::unbounded_channel();
        Worker {
            policy: Arc::new(Policy::from_section(&section).unwrap()),
            writes: writer.handle(),
            shared: Arc::clone(shared),
            events,
            link: CompositorLink::default(),
            apps: AppResolver::default(),
            last_context: None,
            pending_context: None,
            generation: 0,
            last_snapshot: Instant::now(),
            capturing: None,
            scheduler: CaptureScheduler::default(),
            capture_output: CaptureOutput::default(),
            retention: Retention::default(),
            agent_windows: AgentWindows::default(),
            retrieval: None,
            key_names: KeyNames::default(),
            vault: VaultRedaction::default(),
            follow_ups: VecDeque::new(),
            actions_since_snapshot: 0,
            last_predictor_snapshot: Instant::now(),
        }
    }

    #[test]
    fn a_queued_observation_and_event_cannot_cross_a_delete() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("context-generation-{}", std::process::id()));
        let writer = Writer::spawn(Store::open_dir(&dir)?)?;
        let shared = Arc::new(Mutex::new(Shared::new(true)));
        let mut worker = worker_with(&shared, &writer);
        let event = Outgoing::Action(0, "test".into());
        assert!(event.current(&shared));
        let stale = Observation::new(
            Timestamp::now(),
            ObservationKind::WindowOpened(WindowRecord {
                ident: WindowIdent("previous".into()),
                title: "private".into(),
                ..WindowRecord::default()
            }),
        );
        if let Ok(mut state) = shared.lock() {
            state.related.doc_key = "old".into();
            state.discard_history();
        }
        assert!(!event.current(&shared));
        worker.observe(stale);
        let live = shared.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
        assert!(live.related.doc_key.is_empty());
        assert_eq!(live.observations_dropped, 1);
        assert!(
            live.engine
                .window(&WindowIdent("previous".into()))
                .is_none()
        );
        drop(live);
        drop(worker);
        drop(writer);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn a_window_on_an_agent_workspace_opens_no_segment_until_the_user_takes_it() {
        let state_dir =
            std::env::temp_dir().join(format!("crown-contextd-agent-{}", std::process::id()));
        let writer = Writer::spawn(Store::open_dir(&state_dir).unwrap()).unwrap();
        let shared = Arc::new(Mutex::new(Shared::new(true)));
        let mut worker = worker_with(&shared, &writer);
        let window = WindowIdent("w".into());
        let on = |output: &str, seconds| {
            Observation::new(
                Timestamp::from_secs(seconds),
                ObservationKind::WindowChanged(WindowRecord {
                    ident: window.clone(),
                    app_id: "org.gnome.TextEditor".into(),
                    title: "notes.txt".into(),
                    output: output.into(),
                    ..WindowRecord::default()
                }),
            )
        };
        let focus = |seconds| {
            Observation::new(
                Timestamp::from_secs(seconds),
                ObservationKind::Focus(Some(window.clone())),
            )
        };
        worker.observe(on("DP-1", 1));
        worker.observe(focus(2));
        worker.observe(on("DP-1", 5));
        assert!(shared.lock().unwrap().engine.window(&window).is_some());

        worker.observe(on("AGENT-1", 6));
        worker.observe(focus(7));
        worker.observe(text(&["what the agent reads"], None));
        {
            let shared = shared.lock().unwrap();
            assert!(shared.engine.window(&window).is_none());
            assert!(shared.engine.open_segment_of(&window).is_none());
        }

        worker.observe(on("DP-1", 9));
        assert!(shared.lock().unwrap().engine.window(&window).is_some());
        drop(worker);
        drop(writer);
        let _ = std::fs::remove_dir_all(state_dir);
    }

    #[test]
    fn admitted_text_with_a_secret_keeps_its_lines_without_values() {
        let state_dir =
            std::env::temp_dir().join(format!("crown-contextd-pipeline-{}", std::process::id()));
        let writer = Writer::spawn(Store::open_dir(&state_dir).unwrap()).unwrap();
        let shared = Arc::new(Mutex::new(Shared::new(true)));
        let mut worker = worker_with(&shared, &writer);
        worker.observe(Observation::new(
            Timestamp::now(),
            ObservationKind::WindowOpened(WindowRecord {
                ident: WindowIdent("w".into()),
                app_id: "org.gnome.TextEditor".into(),
                title: "notes.txt".into(),
                ..WindowRecord::default()
            }),
        ));
        let dropped = || shared.lock().unwrap().observations_dropped;
        worker.observe(text(&["plain notes"], None));
        assert_eq!(dropped(), 0);
        worker.observe(text(&[AWS_KEY], None));
        assert_eq!(dropped(), 0, "the name of the key stays");
        worker.observe(text(&["plain notes"], Some(JWT_URL)));
        assert_eq!(dropped(), 0, "the line stays and the URL loses its token");
        drop(worker);
        drop(writer);
        let _ = std::fs::remove_dir_all(state_dir);
    }
}
