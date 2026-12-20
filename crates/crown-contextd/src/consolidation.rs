//! The nightly work of the memories: it mines procedures from the last 30 days of actions,
//! stores them, gives them to the next-action model and recalibrates the model. It runs on its
//! own thread with its own connection, at most once a day and never on battery.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use context_core::{Action, Micros, TimeRange, TimedAction, Timestamp};
use context_predict::{MiningConfig, Procedure, mine_procedures};
use context_store::{ActionRow, ProcedureRow, Store, StoreError, Write, WriteHandle};

use crate::prediction::UTC_OFFSET;
use crate::shared::Shared;
use crate::util::power_supply::on_battery;

const FIRST_RUN_AFTER: Duration = Duration::from_secs(30 * 60);
const RUN_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_EVERY: Duration = Duration::from_secs(60 * 60);
const STOP_POLL: Duration = Duration::from_secs(1);
const HISTORY: Micros = Micros::from_secs(30 * 24 * 60 * 60);
/// A pause this long between two actions ends a sequence for the miner.
const SEQUENCE_GAP: Micros = Micros::from_secs(30 * 60);

pub(crate) struct Consolidation {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Consolidation {
    pub(crate) fn spawn(
        state_dir: PathBuf,
        shared: Arc<Mutex<Shared>>,
        writes: WriteHandle,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("context-consolidation".to_owned())
            .spawn({
                let stop = Arc::clone(&stop);
                move || run(&state_dir, &shared, &writes, &stop)
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    pub(crate) fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(state_dir: &Path, shared: &Mutex<Shared>, writes: &WriteHandle, stop: &AtomicBool) {
    let mut next_run = Instant::now() + FIRST_RUN_AFTER;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(STOP_POLL);
        if Instant::now() < next_run {
            continue;
        }
        if on_battery() {
            next_run = Instant::now() + RETRY_EVERY;
            continue;
        }
        match Store::open_dir(state_dir).and_then(|store| consolidate(&store, shared, writes)) {
            Ok(found) => tracing::info!(procedures = found, "consolidated the memories"),
            Err(error) => tracing::warn!(%error, "consolidation failed"),
        }
        next_run = Instant::now() + RUN_EVERY;
    }
}

/// Mines, stores and hands over the procedures; gives how many it found.
pub(crate) fn consolidate(
    store: &Store,
    shared: &Mutex<Shared>,
    writes: &WriteHandle,
) -> Result<usize, StoreError> {
    let revision = store.deletion_revision()?;
    let now = Timestamp::now();
    let history = TimeRange::new(Timestamp(now.0.saturating_sub(HISTORY.0)), now);
    let sequences = sequences(&store.actions_between(history)?);
    let config = MiningConfig {
        utc_offset: UTC_OFFSET,
        ..MiningConfig::default()
    };
    let procedures = mine_procedures(&sequences, &config);
    if let Ok(mut shared) = shared.lock() {
        if revision != store.deletion_revision()? {
            return Ok(0);
        }
        writes.send(Write::Procedures(
            procedures
                .iter()
                .map(|procedure| row(procedure, now))
                .collect(),
        ))?;
        let predictor = shared.next_actions.predictor_mut();
        predictor.set_procedures(&procedures);
        predictor.recalibrate();
    }
    Ok(procedures.len())
}

/// The stored actions as the miner takes them: runs with no pause of 30 minutes or more.
fn sequences(rows: &[ActionRow]) -> Vec<Vec<TimedAction>> {
    let mut sequences: Vec<Vec<TimedAction>> = Vec::new();
    let mut last: Option<Timestamp> = None;
    for row in rows {
        let Ok(action) = serde_json::from_str::<Action>(&row.action) else {
            continue;
        };
        if last.is_none_or(|last| row.t.0 - last.0 >= SEQUENCE_GAP.0) {
            sequences.push(Vec::new());
        }
        last = Some(row.t);
        if let Some(sequence) = sequences.last_mut() {
            sequence.push(TimedAction::new(action, row.t));
        }
    }
    sequences
}

fn row(procedure: &Procedure, now: Timestamp) -> ProcedureRow {
    let confidence = if procedure.next_step_confidence.is_empty() {
        0.0
    } else {
        procedure.next_step_confidence.iter().sum::<f32>()
            / procedure.next_step_confidence.len() as f32
    };
    ProcedureRow {
        steps: serde_json::to_string(&procedure.steps).unwrap_or_default(),
        support: procedure.support,
        days: procedure.distinct_days,
        confidence,
        first_seen: now,
        last_seen: now,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::prediction::stored_action;

    fn row_at(seconds: i64, action: &Action) -> ActionRow {
        ActionRow {
            t: Timestamp::from_secs(seconds),
            action: stored_action(action),
            project: None,
        }
    }

    #[test]
    fn a_long_pause_starts_a_new_sequence() {
        let copy = Action::Copy;
        let rows = [
            row_at(0, &copy),
            row_at(60, &copy),
            row_at(60 + 31 * 60, &copy),
        ];
        let lengths: Vec<usize> = sequences(&rows).iter().map(Vec::len).collect();
        assert_eq!(lengths, [2, 1]);
    }

    #[test]
    fn a_routine_on_several_days_becomes_a_procedure() {
        let dir = std::env::temp_dir().join(format!("consolidation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let writer = context_store::Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
        let steps = [
            Action::RunInTerminal {
                command_head: "git commit".into(),
            },
            Action::RunInTerminal {
                command_head: "git push".into(),
            },
            Action::Visit {
                site: context_core::Label::Named("github.com".into()),
            },
        ];
        let day = 24 * 60 * 60;
        let start = Timestamp::now().0 / 1_000_000 - 10 * day;
        for day_index in 0..6 {
            for (step_index, step) in steps.iter().enumerate() {
                let at = start + day_index * day + i64::try_from(step_index).unwrap() * 30;
                writer
                    .handle()
                    .send(Write::Action {
                        row: row_at(at, step),
                        app_key: None,
                    })
                    .unwrap();
            }
        }
        writer.handle().flush().unwrap();
        let shared = Mutex::new(Shared::new(true));
        let found =
            consolidate(&Store::open_dir(&dir).unwrap(), &shared, &writer.handle()).unwrap();
        assert!(found >= 1);
        writer.handle().flush().unwrap();
        assert!(Store::open_dir(&dir).unwrap().count("procedures").unwrap() >= 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
