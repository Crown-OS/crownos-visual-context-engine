//! The Context API served over crownos-ipc.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use context_collect::BridgeHandle;
use context_core::{CommandRun, Micros, Observation, ObservationKind, Timestamp};
use context_protocol::context::{ActionRecorded, ContextChanged, PeerHandler, SegmentClosed};
use context_protocol::{
    CommandReport, ContextPack, CurrentContext, EpisodeId, EpisodeView, Explanation, ForgetReport,
    ForgetRequest, Granularity, MemoryAssertion, MemoryKind, MemoryRef, PredictedAction,
    Provenance, ResultKind, SearchHit, SearchQuery, SearchResults, SegmentView, SourceKind, Status,
    Timeline, TimelineQuery,
};
use context_store::{Store, Write, WriteHandle};
use crownos_config::schema::Scope;
use crownos_ipc::{Caller, RemoteError, Server};

use crate::access::{CallerScopes, Grants, is_shell_hook, redact_context};
use crate::api_inlet::ApiInlet;
use crate::browser::BrowserReports;
use crate::context_pack::Snapshot;
use crate::pipeline::Outgoing;
use crate::shared::Shared;
use crate::util::time_range::resolve;

const MAX_RESULTS: u32 = 200;
const DESKTOP_CONTEXT: &str = "desktop";
const MAX_PREDICTIONS: u32 = 12;

/// The context a preference is kept in: the project, or the whole desktop.
fn preference_context(project: Option<&str>) -> String {
    project.map_or_else(
        || DESKTOP_CONTEXT.to_owned(),
        |project| format!("project:{project}"),
    )
}

const MAX_COMMAND_HEAD: usize = 80;
const MAX_DIRECTORY: usize = 4096;

/// A command report as the pipeline takes it, or `None` when it is not what the hook sends: a
/// head that the policy would not keep as it is, or a directory that is not absolute.
fn command_run(report: CommandReport) -> Option<CommandRun> {
    let head_is_clean = report.head.len() <= MAX_COMMAND_HEAD
        && context_policy::command_head(&report.head).as_deref() == Some(report.head.as_str());
    let directory_is_path =
        report.directory.starts_with('/') && report.directory.len() <= MAX_DIRECTORY;
    (head_is_clean && directory_is_path).then(|| CommandRun {
        head: report.head,
        directory: report.directory,
        exit_code: report.exit_code,
        duration: Micros(
            i64::try_from(report.duration_ms)
                .unwrap_or(i64::MAX)
                .saturating_mul(1_000),
        ),
    })
}

pub(crate) struct Storage {
    pub(crate) reader: Store,
    pub(crate) writes: WriteHandle,
}

pub(crate) struct Api {
    branch_guard: crate::branch_guard::BranchGuard,
    invalidate_except: Option<crownos_ipc::PeerId>,
    shared: Arc<Mutex<Shared>>,
    storage: Option<Storage>,
    bridge: Option<BridgeHandle>,
    grants: Grants,
    inlet: ApiInlet,
    browser: BrowserReports,
    demand: Option<crate::on_demand::Reader>,
}

impl Api {
    pub(crate) const fn new(
        shared: Arc<Mutex<Shared>>,
        storage: Option<Storage>,
        bridge: Option<BridgeHandle>,
        grants: Grants,
        inlet: ApiInlet,
        browser: BrowserReports,
        demand: Option<crate::on_demand::Reader>,
    ) -> Self {
        Self {
            branch_guard: crate::branch_guard::BranchGuard::new(),
            invalidate_except: None,
            shared,
            storage,
            bridge,
            grants,
            inlet,
            browser,
            demand,
        }
    }

    pub(crate) fn prune(&mut self, server: &mut Server, days: u32) -> anyhow::Result<()> {
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let mut live = self
            .shared
            .lock()
            .map_err(|_| anyhow::anyhow!("history unavailable"))?;
        if crate::retention::prune(days, Timestamp::now(), &storage.writes)? {
            live.discard_history();
            drop(live);
            self.browser.clear();
            server.drop_peers_where(|_| true);
        }
        Ok(())
    }

    pub(crate) fn invalidate_clients(&mut self, server: &mut Server) {
        if let Some(peer) = self.invalidate_except.take() {
            server.drop_peers_where(|caller| caller.peer != peer);
        }
    }

    fn storage(&self) -> Result<&Storage, RemoteError> {
        self.storage
            .as_ref()
            .ok_or_else(|| RemoteError::new(RemoteError::UNAUTHORIZED, "history disabled"))
    }

    /// The caller's scopes, after checking `scope`; a refusal is audited.
    fn authorize(
        &self,
        caller: Caller<'_>,
        action: &str,
        scope: Option<Scope>,
    ) -> Result<CallerScopes, RemoteError> {
        if scope.is_some() {
            self.storage()?;
        }
        let scopes = self.grants.of(caller);
        let allowed = match scope {
            Some(scope) => scopes.require(scope),
            None => scopes.require_any(),
        };
        if let Err(error) = allowed {
            self.audit(
                &scopes.actor(),
                "refused",
                format!("{action}: {}", error.message),
            );
            return Err(error);
        }
        Ok(scopes)
    }

    fn shared(&self) -> Result<std::sync::MutexGuard<'_, Shared>, RemoteError> {
        self.shared
            .lock()
            .map_err(|_| RemoteError::new(RemoteError::HANDLER, "engine state poisoned"))
    }

    fn audit(&self, actor: &str, action: &str, detail: String) {
        let Some(storage) = &self.storage else {
            return;
        };
        let _ = storage.writes.send(Write::Audit {
            actor: actor.to_owned(),
            action: action.to_owned(),
            detail,
            t: Timestamp::now(),
        });
    }
}

fn store_error(error: &context_store::StoreError) -> RemoteError {
    RemoteError::new(RemoteError::HANDLER, error.to_string())
}

/// Sends an event to the subscribers whose grant allows it, or drops the
/// peers whose grant is gone.
pub(crate) fn send_event(server: &mut Server, grants: &Grants, outgoing: Outgoing) {
    let sent = match outgoing {
        Outgoing::Context(_, context) => {
            grants.keep_keys_of(&server.peer_ids());
            send_context(server, grants, &context)
        }
        Outgoing::Segment(_, segment) => server.emit_where(&SegmentClosed { segment }, |caller| {
            grants.of(caller).scopes.contains(Scope::Text)
        }),
        Outgoing::Action(_, action) => server.emit_where(&ActionRecorded { action }, |caller| {
            grants.of(caller).scopes.contains(Scope::Metadata)
        }),
        Outgoing::Prune | Outgoing::Answered { .. } => Ok(()),
        Outgoing::GrantsChanged => {
            grants.keep_keys_of(&server.peer_ids());
            let dropped = server.drop_peers_where(|caller| grants.of(caller).scopes.is_empty());
            if !dropped.is_empty() {
                tracing::info!(peers = dropped.len(), "dropped callers whose grant is gone");
            }
            Ok(())
        }
    };
    if let Err(error) = sent {
        tracing::debug!(%error, "event not delivered");
    }
}

/// The full context to text callers, without titles to metadata callers.
fn send_context(
    server: &mut Server,
    grants: &Grants,
    context: &context_protocol::CurrentContext,
) -> Result<(), crownos_ipc::Error> {
    let full_scope = crownos_config::schema::ScopeSet::EMPTY
        .with(Scope::Metadata)
        .with(Scope::Text);
    let metadata_scope = crownos_config::schema::ScopeSet::EMPTY.with(Scope::Metadata);
    for (scope, wants) in [(full_scope, true), (metadata_scope, false)] {
        let Some(context) = redact_context(context, scope) else {
            continue;
        };
        server.emit_where(&ContextChanged { context }, |caller| {
            let scopes = grants.of(caller).scopes;
            scopes.contains(Scope::Metadata) && scopes.contains(Scope::Text) == wants
        })?;
    }
    Ok(())
}

impl PeerHandler for Api {
    fn branch_history_v1(
        &mut self,
        caller: Caller<'_>,
        terminal: String,
    ) -> Result<Option<Vec<context_protocol::BranchObservation>>, RemoteError> {
        let scopes = self.authorize(caller, "branch_history", Some(Scope::Text))?;
        scopes.require(Scope::Metadata)?;
        if terminal.len() > 128 || !crate::on_demand::terminal(&terminal) {
            return Ok(None);
        }
        let range = resolve(context_protocol::TimeSelector::Yesterday)?;
        let result = self
            .storage()?
            .reader
            .branch_history(&terminal, range)
            .map_err(|error| store_error(&error))?
            .filter(|rows| self.branch_guard.clear(rows))
            .map(|rows| {
                rows.into_iter()
                    .map(|row| context_protocol::BranchObservation {
                        segment: row.segment,
                        observed: row.observed,
                        branch: row.branch,
                    })
                    .collect()
            });
        let current = self.grants.of(caller);
        current.require(Scope::Metadata)?;
        current.require(Scope::Text)?;
        self.audit(&scopes.actor(), "branch_history", "yesterday".into());
        Ok(result)
    }

    fn focused_v1(
        &mut self,
        caller: Caller<'_>,
        start: bool,
    ) -> Result<context_protocol::FocusedReply, RemoteError> {
        let scopes = self.grants.of(caller);
        scopes.require(Scope::Metadata)?;
        scopes.require(Scope::Text)?;
        let reader = self.demand.as_mut().ok_or_else(|| {
            RemoteError::new(RemoteError::UNAUTHORIZED, "on-demand mode disabled")
        })?;
        Ok(reader.request(caller.peer, start, self.grants.clone(), scopes.key))
    }

    fn status(&mut self, caller: Caller<'_>) -> Result<Status, RemoteError> {
        self.authorize(caller, "status", None)?;
        let shared = self.shared()?;
        Ok(Status {
            state: shared.capture_state(),
            pause_reason: shared.pause_reason.clone(),
            compositor_connected: self.bridge.as_ref().is_some_and(BridgeHandle::is_connected),
            observations_seen: shared.observations_seen,
            observations_dropped: shared.observations_dropped,
            open_segments: u32::from(shared.engine.working_memory().segment.is_some()),
            pending_writes: 0,
        })
    }

    fn current_context(&mut self, caller: Caller<'_>) -> Result<CurrentContext, RemoteError> {
        let scopes = self.authorize(caller, "current_context", Some(Scope::Metadata))?;
        let context = self.shared()?.engine.current_context(Timestamp::now());
        redact_context(&context, scopes.scopes)
            .ok_or_else(|| RemoteError::new(RemoteError::UNAUTHORIZED, "no metadata scope"))
    }

    fn search(
        &mut self,
        caller: Caller<'_>,
        query: SearchQuery,
    ) -> Result<SearchResults, RemoteError> {
        let raw_wanted = query.redaction == context_protocol::Redaction::Raw;
        let needed = if raw_wanted { Scope::Raw } else { Scope::Text };
        let scopes = self.authorize(caller, "search", Some(needed))?;
        if raw_wanted {
            scopes.require(Scope::Text)?;
        }
        let started = Instant::now();
        let limit = query.limit.clamp(1, MAX_RESULTS);
        if !query.kinds.is_empty() && !query.kinds.contains(&ResultKind::Segment) {
            return Ok(SearchResults {
                hits: Vec::new(),
                took_ms: 0,
            });
        }
        let range = query.time.map(resolve).transpose()?;
        let mut hits = Vec::new();
        let text_hits = self
            .storage()?
            .reader
            .search_text_in(&query.text, limit, range, query.app_key.as_deref())
            .map_err(|error| store_error(&error))?;
        let locator_hits = self
            .storage()?
            .reader
            .search_locators_in(&query.text, limit, range, query.app_key.as_deref())
            .map_err(|error| store_error(&error))?;
        let mut seen = std::collections::BTreeSet::new();
        let candidates = text_hits
            .into_iter()
            .map(|hit| (hit.segment_id, Some(hit)))
            .chain(locator_hits.into_iter().map(|id| (id, None)));
        for (segment_id, hit) in candidates {
            if !seen.insert(segment_id) {
                continue;
            }
            let Some(row) = self
                .storage()?
                .reader
                .segment(segment_id)
                .map_err(|error| store_error(&error))?
            else {
                continue;
            };
            if range.is_some_and(|range| !range.overlaps(&row.segment.range)) {
                continue;
            }
            if query
                .app_key
                .as_ref()
                .is_some_and(|key| *key != row.app_key)
            {
                continue;
            }
            let (source, observed, score, redacted) = match hit {
                Some(hit) => {
                    let source = match hit.source.as_str() {
                        "a11y" => SourceKind::Accessibility,
                        "ocr" => SourceKind::Ocr,
                        "crownui" => SourceKind::CrownUi,
                        "vlm" => SourceKind::Vision,
                        _ => continue,
                    };
                    let snippet = (query.redaction != context_protocol::Redaction::SummaryOnly)
                        .then_some(hit.snippet);
                    (
                        source,
                        hit.observed,
                        hit.rank.abs() / (1.0 + hit.rank.abs()),
                        snippet,
                    )
                }
                None => (SourceKind::Compositor, row.segment.range.start, 0.6, None),
            };
            hits.push(SearchHit {
                kind: ResultKind::Segment,
                id: segment_id.0,
                app_key: row.app_key,
                title: row.segment.title.clone(),
                doc_key: row.segment.doc_key.to_string(),
                t_start: row.segment.range.start,
                episode: row.segment.episode,
                snippet: redacted,
                score,
                confidence: 0.95,
                provenance: vec![Provenance {
                    source,
                    source_id: format!("segment:{segment_id}"),
                    t: observed,
                    snippet: None,
                }],
            });
            if u32::try_from(hits.len()).unwrap_or(u32::MAX) >= limit {
                break;
            }
        }
        self.audit(&scopes.actor(), "search", format!("{} hits", hits.len()));
        Ok(SearchResults {
            hits,
            took_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
        })
    }

    fn timeline(
        &mut self,
        caller: Caller<'_>,
        query: TimelineQuery,
    ) -> Result<Timeline, RemoteError> {
        self.authorize(caller, "timeline", Some(Scope::Text))?;
        let range = resolve(query.time)?;
        let segments: Vec<SegmentView> = self
            .storage()?
            .reader
            .segments_between(range, query.app_key.as_deref(), query.min_importance)
            .map_err(|error| store_error(&error))?
            .iter()
            .map(|row| SegmentView::from(&row.segment))
            .collect();
        let episodes = match query.granularity {
            Granularity::Segment => Vec::new(),
            Granularity::Episode => self
                .storage()?
                .reader
                .episodes_between(range)
                .map_err(|error| store_error(&error))?
                .iter()
                .map(|episode| {
                    let members = segments
                        .iter()
                        .filter(|segment| episode.segments.contains(&segment.id))
                        .cloned()
                        .collect();
                    EpisodeView::new(episode, members)
                })
                .collect(),
        };
        Ok(Timeline {
            range,
            day_summary: None,
            segments,
            episodes,
        })
    }

    fn episode(
        &mut self,
        caller: Caller<'_>,
        id: EpisodeId,
    ) -> Result<Option<EpisodeView>, RemoteError> {
        self.authorize(caller, "episode", Some(Scope::Text))?;
        let everything = context_core::TimeRange::new(Timestamp(0), Timestamp(i64::MAX));
        let Some(episode) = self
            .storage()?
            .reader
            .episodes_between(everything)
            .map_err(|error| store_error(&error))?
            .into_iter()
            .find(|episode| episode.id == id)
        else {
            return Ok(None);
        };
        let mut members = Vec::new();
        for segment in &episode.segments {
            if let Some(row) = self
                .storage()?
                .reader
                .segment(*segment)
                .map_err(|error| store_error(&error))?
            {
                members.push(SegmentView::from(&row.segment));
            }
        }
        Ok(Some(EpisodeView::new(&episode, members)))
    }

    fn explain(
        &mut self,
        caller: Caller<'_>,
        memory: MemoryRef,
    ) -> Result<Explanation, RemoteError> {
        self.authorize(caller, "explain", Some(Scope::Text))?;
        let evidence = match memory.kind {
            MemoryKind::Segment => self
                .storage()?
                .reader
                .segment(context_core::SegmentId(memory.id))
                .map_err(|error| store_error(&error))?
                .map(|row| {
                    vec![Provenance {
                        source: SourceKind::Compositor,
                        source_id: format!("focus:{}", row.segment.range.start.0),
                        t: row.segment.range.start,
                        snippet: Some(row.segment.title),
                    }]
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(Explanation {
            memory,
            evidence,
            derived_from: Vec::new(),
        })
    }

    /// Two kinds of assertion are stored:
    /// - `Preference`: what happened to a suggestion. `key` is the suggested action, `value` is
    ///   `picked`, `dismissed`, `ignored` or `cancelled`, and `project` is the context, or the
    ///   whole desktop when it is `None`.
    /// - `Note`: a fact about `project`, with `value` as its text, after secret redaction.
    fn remember(
        &mut self,
        caller: Caller<'_>,
        assertion: MemoryAssertion,
    ) -> Result<MemoryRef, RemoteError> {
        let scopes = self.authorize(caller, "remember", Some(Scope::MemoryWrite))?;
        self.audit(
            &scopes.actor(),
            "remember",
            format!(
                "{:?} {} by {:?}",
                assertion.kind, assertion.key, assertion.source
            ),
        );
        let now = Timestamp::now();
        match assertion.kind {
            MemoryKind::Preference => {
                let outcome = context_store::SuggestionOutcome::parse(&assertion.value)
                    .ok_or_else(|| {
                        RemoteError::new(
                            RemoteError::HANDLER,
                            "a preference value is picked, dismissed, ignored or cancelled",
                        )
                    })?;
                self.storage()?
                    .writes
                    .send(Write::SuggestionOutcome {
                        action: assertion.key,
                        context_key: preference_context(assertion.project.as_deref()),
                        outcome,
                        t: now,
                    })
                    .map_err(|error| store_error(&error))?;
                Ok(MemoryRef {
                    kind: MemoryKind::Preference,
                    id: 0,
                })
            }
            MemoryKind::Note => {
                let project = assertion.project.ok_or_else(|| {
                    RemoteError::new(RemoteError::HANDLER, "a note needs a project")
                })?;
                let text = context_policy::redact_secrets(&assertion.value).into_owned();
                let id = self
                    .storage()?
                    .writes
                    .note(project, text, now)
                    .map_err(|error| store_error(&error))?;
                Ok(MemoryRef {
                    kind: MemoryKind::Fact,
                    id: id.unsigned_abs(),
                })
            }
            _ => Err(RemoteError::new(
                RemoteError::HANDLER,
                "remember stores preferences and notes",
            )),
        }
    }

    fn forget(
        &mut self,
        caller: Caller<'_>,
        request: ForgetRequest,
    ) -> Result<ForgetReport, RemoteError> {
        let scopes = self.authorize(caller, "forget", Some(Scope::MemoryDelete))?;
        let range = resolve(request.time)?;
        let mut live = self.shared()?;
        let outcome = self
            .storage()?
            .writes
            .forget(range, request.app_key)
            .map_err(|error| store_error(&error))?;
        live.discard_history();
        drop(live);
        self.browser.clear();
        self.invalidate_except = Some(caller.peer);
        self.audit(&scopes.actor(), "forget", format!("{outcome:?}"));
        Ok(ForgetReport {
            events: outcome.events,
            segments: outcome.segments,
            text_lines: outcome.text_lines,
            frames: outcome.frames,
            episodes_removed: outcome.episodes_removed,
        })
    }

    fn pause(&mut self, caller: Caller<'_>, seconds: u64) {
        let Ok(scopes) = self.authorize(caller, "pause", Some(Scope::Pause)) else {
            return;
        };
        self.inlet.pause(seconds);
        self.audit(&scopes.actor(), "pause", seconds.to_string());
    }

    fn resume(&mut self, caller: Caller<'_>) {
        let Ok(scopes) = self.authorize(caller, "resume", Some(Scope::Pause)) else {
            return;
        };
        self.inlet.resume();
        self.audit(&scopes.actor(), "resume", String::new());
    }

    fn report_browser(
        &mut self,
        caller: Caller<'_>,
        report: context_protocol::BrowserReport,
    ) -> Result<(), RemoteError> {
        self.storage()?;
        let key = self.grants.key_of(caller);
        if !crate::browser::may_report(&self.grants, key.as_ref()) {
            let actor = key.map_or_else(|| "unknown".to_owned(), |key| key.to_string());
            self.audit(
                &actor,
                "refused",
                "report_browser: not the browser host".to_owned(),
            );
            return Err(RemoteError::new(
                RemoteError::UNAUTHORIZED,
                "only crown-context-browser may report",
            ));
        }
        let mut shared = self
            .shared
            .lock()
            .map_err(|_| RemoteError::new(RemoteError::HANDLER, "engine state poisoned"))?;
        self.browser.take(&mut shared, &report)
    }

    fn predict_next(
        &mut self,
        caller: Caller<'_>,
        count: u32,
    ) -> Result<Vec<PredictedAction>, RemoteError> {
        self.authorize(caller, "predict_next", Some(Scope::Metadata))?;
        let shared = self.shared()?;
        let project = shared
            .engine
            .working_memory()
            .segment
            .as_ref()
            .and_then(|segment| segment.cwd.clone());
        let count = usize::try_from(count.min(MAX_PREDICTIONS)).unwrap_or(0);
        Ok(shared
            .next_actions
            .predict(project.as_deref(), Timestamp::now(), count))
    }

    fn context_pack(
        &mut self,
        caller: Caller<'_>,
        budget_tokens: u32,
    ) -> Result<ContextPack, RemoteError> {
        let scopes = self.authorize(caller, "context_pack", Some(Scope::Metadata))?;
        let with_text = scopes.scopes.contains(Scope::Text);
        let now = Timestamp::now();
        let snapshot = {
            let shared = self.shared()?;
            let context = redact_context(&shared.engine.current_context(now), scopes.scopes)
                .ok_or_else(|| RemoteError::new(RemoteError::UNAUTHORIZED, "no metadata scope"))?;
            Snapshot::of(&shared, context, now)
        };
        let preference_key = preference_context(snapshot.project());
        snapshot
            .into_pack(
                &self.storage()?.reader,
                &preference_key,
                with_text,
                budget_tokens,
                now,
            )
            .map_err(|error| store_error(&error))
    }

    fn report_command(
        &mut self,
        caller: Caller<'_>,
        report: CommandReport,
    ) -> Result<(), RemoteError> {
        self.storage()?;
        if !is_shell_hook(&self.grants, caller) {
            self.audit(
                &self.grants.of(caller).actor(),
                "refused",
                "report_command: not the shell hook".to_owned(),
            );
            return Err(RemoteError::new(
                RemoteError::UNAUTHORIZED,
                "only the shell hook may report commands",
            ));
        }
        if let Some(run) = command_run(report) {
            self.inlet.observe(Observation::new(
                Timestamp::now(),
                ObservationKind::Command(run),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod command_report_tests {
    use super::*;

    fn report(head: &str, directory: &str) -> CommandReport {
        CommandReport {
            head: head.to_owned(),
            directory: directory.to_owned(),
            exit_code: 101,
            duration_ms: 2_500,
        }
    }

    #[test]
    fn a_clean_head_is_kept() {
        let run = command_run(report("cargo test", "/home/u/web")).unwrap();
        assert_eq!(run.head, "cargo test");
        assert!(!run.succeeded());
        assert_eq!(run.duration, Micros(2_500_000));
    }

    #[test]
    fn a_head_with_arguments_or_a_relative_directory_is_refused() {
        assert!(command_run(report("curl -H Bearer abc", "/home/u")).is_none());
        assert!(command_run(report("cargo test", "web")).is_none());
        assert!(command_run(report(" cargo test", "/home/u")).is_none());
    }
}
