//! One thread owns the write connection. Writes queue on a channel and land in one transaction
//! per batch, so a burst of observations costs one fsync.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use context_core::{Episode, FrameRecord, Observation, Segment, SegmentId, TimeRange, Timestamp};

use context_semantic::{EntityKind, EntityName};

use crate::memory::{
    self, actions::ActionRow, preferences::SuggestionOutcome, procedures::ProcedureRow,
};
use crate::queries::{self, ForgetOutcome, TextLine};
use crate::store::{Store, StoreError};

/// How long a stop waits for the store writer thread.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// The most a batch waits before it commits.
const COALESCE: Duration = Duration::from_millis(250);
const QUEUE_DEPTH: usize = 4_096;

/// One thing to persist.
#[derive(Debug)]
pub enum Write {
    App {
        app_key: String,
        app_id: String,
        name: String,
    },
    Event {
        observation: Observation,
        app_key: Option<String>,
        t_end: Timestamp,
    },
    Segment(Box<Segment>),
    Episode(Box<Episode>),
    TextLines {
        segment: SegmentId,
        lines: Vec<TextLine>,
    },
    /// The metadata of one analysed capture. It has no pixel and no path.
    Frame {
        segment: SegmentId,
        frame: FrameRecord,
        t: Timestamp,
    },
    WorkingMemory {
        snapshot: Vec<u8>,
        t: Timestamp,
    },
    Audit {
        actor: String,
        action: String,
        detail: String,
        t: Timestamp,
    },
    Forget {
        range: TimeRange,
        app_key: Option<String>,
        reply: mpsc::Sender<Result<ForgetOutcome, String>>,
    },
    /// Learns entities and facts from a segment that closed; send it after the segment.
    Learn(Box<Segment>),
    Action {
        row: ActionRow,
        app_key: Option<String>,
    },
    SuggestionOutcome {
        action: String,
        context_key: String,
        outcome: SuggestionOutcome,
        t: Timestamp,
    },
    Note {
        project: String,
        text: String,
        t: Timestamp,
        reply: mpsc::Sender<Result<i64, String>>,
    },
    Procedures(Vec<ProcedureRow>),
    SegmentVector {
        segment: SegmentId,
        space: String,
        bits: Vec<u8>,
        int8: Vec<u8>,
    },
    Predictor {
        snapshot: Vec<u8>,
        t: Timestamp,
    },
    /// Commits what is queued and answers once it is durable.
    Flush(mpsc::Sender<Result<(), String>>),
}

#[derive(Debug, Clone)]
pub struct WriteHandle {
    sender: SyncSender<Option<Write>>,
}

impl WriteHandle {
    /// # Errors
    ///
    /// Fails once the writer thread has ended.
    pub fn send(&self, write: Write) -> Result<(), StoreError> {
        self.sender
            .send(Some(write))
            .map_err(|_| StoreError::WriterGone)
    }

    /// Waits until everything sent before is committed.
    ///
    /// # Errors
    ///
    /// Fails once the writer thread has ended.
    pub fn flush(&self) -> Result<(), StoreError> {
        let (reply, done) = mpsc::channel();
        self.send(Write::Flush(reply))?;
        done.recv()
            .map_err(|_| StoreError::WriterGone)?
            .map_err(StoreError::Batch)
    }

    /// Stores a note about `project` and waits for its fact id.
    ///
    /// # Errors
    ///
    /// Fails when the writer is gone or the note is not stored.
    pub fn note(&self, project: String, text: String, t: Timestamp) -> Result<i64, StoreError> {
        let (reply, answer) = mpsc::channel();
        self.send(Write::Note {
            project,
            text,
            t,
            reply,
        })?;
        answer
            .recv()
            .map_err(|_| StoreError::WriterGone)?
            .map_err(StoreError::Batch)
    }

    /// Forgets a range and waits for the counts.
    ///
    /// # Errors
    ///
    /// Fails once the writer thread has ended or the deletion failed.
    pub fn forget(
        &self,
        range: TimeRange,
        app_key: Option<String>,
    ) -> Result<ForgetOutcome, StoreError> {
        let (reply, outcome) = mpsc::channel();
        self.send(Write::Forget {
            range,
            app_key,
            reply,
        })?;
        outcome
            .recv()
            .map_err(|_| StoreError::WriterGone)?
            .map_err(StoreError::Forget)
    }
}

#[derive(Debug)]
pub struct Writer {
    thread: Option<JoinHandle<()>>,
    handle: WriteHandle,
}

impl Writer {
    /// Takes the store's connection onto its own thread.
    ///
    /// # Errors
    ///
    /// Fails when the thread cannot be spawned.
    pub fn spawn(store: Store) -> Result<Self, std::io::Error> {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_DEPTH);
        let thread = std::thread::Builder::new()
            .name("context-writer".to_owned())
            .spawn(move || run(store, &receiver))?;
        Ok(Self {
            thread: Some(thread),
            handle: WriteHandle { sender },
        })
    }

    pub fn handle(&self) -> WriteHandle {
        self.handle.clone()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // A cloned handle can outlive its owner. End the stream explicitly.
        let _ = self.handle.sender.send(None);
        if let Some(thread) = self.thread.take()
            && !context_core::join_within(thread, STOP_WAIT)
        {
            tracing::warn!(waited = ?STOP_WAIT, "the store writer thread did not stop; leaving it");
        }
    }
}

fn run(mut store: Store, receiver: &Receiver<Option<Write>>) {
    let mut pending_failure = None;
    loop {
        let Ok(Some(first)) = receiver.recv() else {
            return;
        };
        let mut batch = Vec::new();
        let deadline = Instant::now() + COALESCE;
        let mut next = first;
        let mut stopping = false;
        let barrier = loop {
            if matches!(
                next,
                Write::Flush(_) | Write::Forget { .. } | Write::Note { .. }
            ) {
                break Some(next);
            }
            batch.push(next);
            if batch.len() == QUEUE_DEPTH || Instant::now() >= deadline {
                break None;
            }
            match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Some(write)) => next = write,
                Ok(None) => {
                    stopping = true;
                    break None;
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break None,
            }
        };
        let result = apply(&mut store, batch, barrier.as_ref());
        if let Err(error) = &result {
            tracing::error!(%error, "a batch of writes was rolled back");
            match &barrier {
                Some(Write::Forget { reply, .. }) => {
                    let _ = reply.send(Err(error.to_string()));
                }
                Some(Write::Note { reply, .. }) => {
                    let _ = reply.send(Err(error.to_string()));
                }
                _ => pending_failure = Some(error.to_string()),
            }
        }
        if stopping {
            return;
        }
        if let Some(Write::Flush(reply)) = barrier {
            let _ = reply.send(pending_failure.take().map_or(Ok(()), Err));
        }
    }
}

fn apply(store: &mut Store, batch: Vec<Write>, barrier: Option<&Write>) -> Result<(), StoreError> {
    let connection = store.connection_mut();
    let transaction = connection.transaction()?;

    for write in batch {
        match write {
            Write::App {
                app_key,
                app_id,
                name,
            } => {
                queries::upsert_app(&transaction, &app_key, &app_id, &name)?;
            }
            Write::Event {
                observation,
                app_key,
                t_end,
            } => {
                queries::insert_event(&transaction, &observation, app_key.as_deref(), t_end)?;
            }
            Write::Segment(segment) => queries::upsert_segment(&transaction, &segment)?,
            Write::Episode(episode) => queries::upsert_episode(&transaction, &episode)?,
            Write::TextLines { segment, lines } => {
                queries::insert_text_lines(&transaction, segment, &lines)?;
            }
            Write::Frame { segment, frame, t } => {
                queries::insert_frame(&transaction, segment, &frame, t)?;
            }
            Write::WorkingMemory { snapshot, t } => {
                queries::save_working_memory(&transaction, &snapshot, t)?;
            }
            Write::Audit {
                actor,
                action,
                detail,
                t,
            } => queries::audit(&transaction, &actor, &action, &detail, t)?,
            Write::Learn(segment) => {
                memory::semantic::learn_from_segment(&transaction, &segment)?;
            }
            Write::Action { row, app_key } => {
                memory::actions::insert_action(&transaction, &row, app_key.as_deref())?;
            }
            Write::SuggestionOutcome {
                action,
                context_key,
                outcome,
                t,
            } => memory::preferences::record_outcome(
                &transaction,
                &action,
                &context_key,
                outcome,
                t,
            )?,
            Write::SegmentVector {
                segment,
                space,
                bits,
                int8,
            } => memory::retrieval::insert_vector(&transaction, segment, &space, &bits, &int8)?,
            Write::Procedures(procedures) => {
                memory::procedures::upsert_procedures(&transaction, &procedures)?;
            }
            Write::Predictor { snapshot, t } => {
                memory::predictor::save_predictor(&transaction, &snapshot, t)?;
            }
            Write::Flush(_) | Write::Forget { .. } | Write::Note { .. } => {
                return Err(StoreError::Batch("misplaced write barrier".into()));
            }
        }
    }
    match barrier {
        Some(Write::Forget {
            range,
            app_key,
            reply,
        }) => {
            let outcome = queries::forget(&transaction, *range, app_key.as_deref())?;
            transaction.commit()?;
            let _ = reply.send(Ok(outcome));
        }
        Some(Write::Note {
            project,
            text,
            t,
            reply,
        }) => {
            let project = EntityName::new(EntityKind::Project, project.clone());
            let outcome = memory::semantic::note(&transaction, &project, text, *t)?;
            transaction.commit()?;
            let _ = reply.send(Ok(outcome));
        }
        _ => transaction.commit()?,
    }
    Ok(())
}
