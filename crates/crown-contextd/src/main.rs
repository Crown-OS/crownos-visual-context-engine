//! `crown-contextd`: observes through the compositor bridge (or a replayed trace), passes every
//! observation through the policy, lets the engine segment it, persists what it should, and
//! answers the Context API on crownos-ipc.

mod access;
mod accessibility_host;
mod agent_windows;
mod api;
mod api_inlet;
mod branch_guard;
mod browser;
mod capture;
mod capture_output;
mod consolidation;
mod context_pack;
mod key_names;
mod local_sensitivity;
mod logging;
mod on_demand;
mod pipeline;
#[cfg(test)]
mod pipeline_privacy_tests;
mod prediction;
mod private_history;
mod resume;
mod retention;
mod retrieval;
mod shared;
mod sleep_guard;
mod structured_text;
mod text_gate;
mod util;
mod vault_redaction;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use clap::Parser;
use context_collect::a11y::{AccessibilityBus, AccessibilityCollector, RecentReadings};
use context_collect::{CompositorBridge, CompositorLink, replay};
use context_eval::Trace;
use context_infer_client::InferdClient;
use context_policy::{Policy, VisualContext};
use context_store::{Store, Writer};
use crownos_config::schema::{ContextAccess, ContextDecision};
use crownos_ipc::adapter::tokio::serve_with_outbox;
use crownos_ipc::{Caller, Error as IpcError, ServiceBuilder};

use crate::access::{Grants, Parked, answer_parked, is_browser_host, park_or_refuse};
use crate::accessibility_host::ContextHost;
use crate::shared::Shared;
use crate::util::paths::state_dir;

const OBSERVATION_QUEUE: usize = 4_096;

#[derive(Debug, Parser)]
#[command(name = "crown-contextd", about, version)]
struct Cli {
    /// Copy an offline legacy store, verify it and ask before retiring the original.
    #[arg(long, conflicts_with_all = ["private_history","initialize_private_history","on_demand","replay"])]
    migrate_private_history: bool,
    /// Create a new passphrase-protected history and serve this session.
    #[arg(long, conflicts_with_all = ["replay","on_demand","private_history"])]
    initialize_private_history: bool,
    /// Unlock private history until lock or compositor disconnect.
    #[arg(long, conflicts_with_all = ["replay","on_demand"])]
    private_history: bool,
    /// Allow one focused terminal read per request. Leave all history closed.
    #[arg(long, conflicts_with = "replay")]
    on_demand: bool,
    /// Replay a trace from context-eval instead of binding the compositor.
    #[arg(long)]
    replay: Option<PathBuf>,
    /// How many times faster than real time a replay runs; 0 is as fast as possible.
    #[arg(long, default_value_t = 0.0)]
    speed: f64,
    /// Where the database and key live; defaults to $XDG_STATE_HOME/crownos/context.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Directory for the IPC socket; defaults to $XDG_RUNTIME_DIR/crownos.
    #[arg(long)]
    socket_dir: Option<PathBuf>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    logging::init();
    let cli = Cli::parse();
    let mut section: VisualContext = crownos_config::load(VisualContext::SECTION);
    if cli.replay.is_some() {
        section.enabled = true;
        section.retention_days = 0;
    }
    if cli.on_demand {
        section.enabled = false;
    }
    let private =
        cli.private_history || cli.initialize_private_history || cli.migrate_private_history;
    anyhow::ensure!(
        !private || section.enabled || cli.migrate_private_history,
        "enable visual context before opening private history"
    );
    let (link, session) = if private {
        let (link, events) = CompositorLink::single_session();
        (link, Some(events))
    } else if cli.replay.is_some() {
        (CompositorLink::with_engine_scope(), None)
    } else {
        (CompositorLink::default(), None)
    };
    let observes_the_compositor =
        cli.replay.is_none() && section.enabled && !cli.migrate_private_history;
    if !section.enabled && !cli.on_demand && !cli.migrate_private_history {
        tracing::warn!(
            "visual_context is not enabled: the engine serves its API but keeps nothing it sees; \
             set `enabled: true` in visual_context.ron to observe"
        );
    }
    let inferd = observes_the_compositor.then(|| InferdClient::new(cli.socket_dir.clone()));
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
        .context("turning off core dumps and ptrace for this process")?;
    let demand = if cli.on_demand {
        let mut rules = section.clone();
        rules.enabled = true;
        Some(on_demand::Reader::new(Policy::from_section(&rules)?))
    } else {
        None
    };
    let policy = Arc::new(Policy::from_section(&section).context("reading visual_context.ron")?);
    // Bind the socket before a thread starts, so a second instance stops before it observes.
    let mut builder = ServiceBuilder::new(context_protocol::SERVICE);
    if let Some(dir) = &cli.socket_dir {
        builder = builder.directory(dir);
    }
    let mut server = match builder.verify_sender_per_frame(true).build() {
        Err(IpcError::Io(error))
            if !private && !cli.on_demand && error.kind() == std::io::ErrorKind::Unsupported =>
        {
            tracing::warn!(%error, "the kernel cannot check each sender; serving without it");
            let mut builder = ServiceBuilder::new(context_protocol::SERVICE);
            if let Some(dir) = &cli.socket_dir {
                builder = builder.directory(dir);
            }
            builder.build().context("binding the context socket")?
        }
        built => built.context("binding the context socket")?,
    };

    let (outlet, observations) = mpsc::sync_channel(OBSERVATION_QUEUE);
    let browser_reports =
        browser::BrowserReports::new(observes_the_compositor.then(|| outlet.clone()));
    let state_dir = cli.state_dir.clone().unwrap_or_else(state_dir);
    let private_bridge = if let Some(events) = session {
        let bridge = CompositorBridge::spawn(outlet.clone(), link.clone())?;
        private_history::guard(events, cli.migrate_private_history)?;
        Some(bridge)
    } else {
        None
    };
    if cli.migrate_private_history {
        private_history::migrate(&state_dir)?;
        tracing::info!("migration complete, private history is closed");
        return Ok(());
    }
    let (storage, writer, initial) = if section.enabled {
        let [reader, write_store, retrieval_store, consolidation_store] = if private {
            private_history::open(&state_dir, cli.initialize_private_history)?
        } else {
            let open = || Store::open_dir(&state_dir);
            [open()?, open()?, open()?, open()?]
        };
        let writer = Writer::spawn(write_store).context("starting writer")?;
        retention::prune(
            section.retention_days,
            context_core::Timestamp::now(),
            &writer.handle(),
        )?;
        let (engine, actions) = resume::resumed(&reader).context("resuming history")?;
        let storage = api::Storage {
            reader,
            writes: writer.handle(),
        };
        (
            Some(storage),
            Some((writer, retrieval_store, consolidation_store)),
            Shared::resumed(engine, actions, true),
        )
    } else {
        (None, None, Shared::new(false))
    };
    link.start_collection();
    let shared = Arc::new(Mutex::new(initial));
    let readings = RecentReadings::default();
    let accessibility = if observes_the_compositor {
        let host = ContextHost::new(link.clone(), Arc::clone(&policy), Arc::clone(&shared));
        Some(
            AccessibilityCollector::spawn(
                outlet.clone(),
                host,
                AccessibilityBus::Session,
                readings.clone(),
            )
            .context("starting the accessibility collector")?,
        )
    } else {
        None
    };
    // Only the reconnecting bridge needs the exposure hook on a later bind.
    let retrieval_inferd = inferd.clone();
    let capturing = if let Some(inferd) = inferd {
        let (missed_reading_sender, missed_readings) = std::sync::mpsc::channel();
        let service = capture::spawn(
            &link,
            outlet.clone(),
            inferd,
            readings.clone(),
            missed_reading_sender,
        )?;
        tokio::spawn({
            let service = Arc::clone(&service);
            async move {
                if let Err(error) = sleep_guard::guard_sleep(service).await {
                    tracing::warn!(%error, "frames are not zeroed before sleep");
                }
            }
        });
        Some(pipeline::Capturing {
            service,
            readings,
            missed_readings,
        })
    } else {
        None
    };
    let api_inlet = api_inlet::ApiInlet::new(Arc::clone(&shared), outlet.clone());
    let bridge = match &cli.replay {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let trace = Trace::from_json(&text).context("parsing the trace")?;
            tracing::info!(observations = trace.observations.len(), "replaying a trace");
            let speed = cli.speed;
            std::thread::Builder::new()
                .name("context-replay".to_owned())
                .spawn(move || replay(trace.observations, &outlet, speed))?;
            None
        }
        None if private => private_bridge,
        None if !observes_the_compositor => None,
        None => Some(
            CompositorBridge::spawn(outlet, link.clone())
                .context("starting the compositor bridge")?,
        ),
    };

    let (events, outbox) = tokio::sync::mpsc::unbounded_channel();
    let grants = Grants::load();
    let _grants_watch = {
        let grants = grants.clone();
        let events = events.clone();
        crownos_config::subscribe_typed::<ContextAccess, _>(ContextAccess::SECTION, move |access| {
            grants.replace(access);
            let _ = events.send(pipeline::Outgoing::GrantsChanged);
        })
    };
    let questions = events.clone();
    let workers = if let Some((writer, retrieval_store, consolidation_store)) = writer {
        let (retrieval, retrieval_handle) = retrieval::Retrieval::spawn(
            retrieval_store,
            retrieval_inferd,
            Arc::clone(&shared),
            writer.handle(),
        )
        .context("starting the retrieval thread")?;
        let pipeline = pipeline::spawn(
            observations,
            policy,
            writer.handle(),
            Arc::clone(&shared),
            events,
            link,
            pipeline::Services {
                capturing,
                retrieval: Some(retrieval_handle),
            },
        )?;
        let consolidation = consolidation::Consolidation::spawn(
            consolidation_store,
            Arc::clone(&shared),
            writer.handle(),
        )
        .context("starting the consolidation thread")?;

        Some((consolidation, pipeline, retrieval, writer))
    } else {
        None
    };

    tracing::info!(
        service = context_protocol::SERVICE,
        "serving the Context API"
    );
    let handler = RefCell::new(api::Api::new(
        Arc::clone(&shared),
        storage,
        bridge,
        grants.clone(),
        api_inlet,
        browser_reports,
        demand,
    ));
    let parked = RefCell::new(Parked::default());
    let mut outbox = outbox;
    let mut expiry = (section.enabled && section.retention_days > 0).then(retention::timer);
    tokio::select! {
        served = serve_with_outbox(
            &mut server,
            |server, peer, message| {
                let key = server
                    .credentials(peer)
                    .and_then(|credentials| grants.key_of(Caller { peer, credentials }));
                if let Some(key) = key.filter(|key| !is_browser_host(key) && grants.decide(Some(key)) == ContextDecision::Ask) {
                    park_or_refuse(server, &mut parked.borrow_mut(), key, peer, message, &questions);
                    return Ok(true);
                }
                let mut api = handler.borrow_mut();
                let result = context_protocol::context::dispatch_with_peer(&mut *api, server, peer, message);
                api.invalidate_clients(server);
                result.map(|()| true)
            },
            |cx| {
                if let Some(timer) = &mut expiry && timer.poll_tick(cx).is_ready() {
                    return std::task::Poll::Ready(Some(pipeline::Outgoing::Prune));
                }
                outbox.poll_recv(cx)
            },
            |server, outgoing| match outgoing {
                pipeline::Outgoing::Prune => {
                    if let Err(error) = handler.borrow_mut().prune(server, section.retention_days) {
                        tracing::error!(%error, "retention failed, closing history");
                        std::process::exit(1);
                    }
                }
                pipeline::Outgoing::Answered { key, answer } => {
                    answer_parked(
                        server,
                        &grants,
                        &mut handler.borrow_mut(),
                        &mut parked.borrow_mut(),
                        &key,
                        answer,
                    );
                    handler.borrow_mut().invalidate_clients(server);
                },
                other if other.current(&shared) => api::send_event(server, &grants, other),
                _ => {},
            },
        ) => served.context("the Context API stopped")?,
        _ = tokio::signal::ctrl_c() => tracing::info!("stopping"),
    }
    drop(accessibility);
    drop(handler);
    if let Some((consolidation, pipeline, retrieval, writer)) = workers {
        consolidation.stop();
        pipeline.stop();
        retrieval.stop();
        drop(writer);
    }
    Ok(())
}
