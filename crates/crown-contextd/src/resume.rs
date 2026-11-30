//! Starts the engine where the last run stopped.

use context_core::{Micros, Timestamp};
use context_engine::{Engine, WorkingMemory};
use context_predict::Predictor;
use context_store::{Store, StoreError};

use crate::prediction::NextActions;

/// Working memory older than this describes a different working session.
const WORKING_MEMORY_MAX_AGE: Micros = Micros::from_secs(12 * 60 * 60);

/// An engine whose new segment and episode ids come after the stored ones, so a restart never
/// writes over an old row, with the recent documents of the last run when it was recent, and
/// the next-action model as it was saved.
pub(crate) fn resumed(store: &Store) -> Result<(Engine, NextActions), StoreError> {
    let point = store.resume_point()?;
    let mut engine = Engine::default().with_next_ids(point.next_segment, point.next_episode);
    let next_actions = match store.load_predictor()? {
        Some(snapshot) => match Predictor::restore(&snapshot) {
            Ok(predictor) => NextActions::new(predictor),
            Err(error) => {
                tracing::info!(%error, "the saved predictor is from another version");
                NextActions::default()
            }
        },
        None => NextActions::default(),
    };
    let oldest_kept = Timestamp(Timestamp::now().0.saturating_sub(WORKING_MEMORY_MAX_AGE.0));
    if let Some((snapshot, saved)) = store.load_working_memory()?
        && saved.0 >= oldest_kept.0
    {
        match WorkingMemory::restore(&snapshot) {
            Ok(memory) => engine.restore_working_memory(memory),
            Err(error) => {
                tracing::info!(%error, "the saved working memory is from another version")
            }
        }
    }
    Ok((engine, next_actions))
}
