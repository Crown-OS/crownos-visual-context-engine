//! Prunes what is older than `retention_days` of `visual_context.ron`.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use context_core::{Micros, TimeRange, Timestamp};
use context_store::{Write, WriteHandle};

const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Default)]
pub(crate) struct Retention {
    last_prune: Option<Instant>,
}

impl Retention {
    /// Asks the writer to forget everything older than `days`, at most once an hour. It does
    /// not wait for the deletion, so the pipeline never stops for it.
    pub(crate) fn prune_when_due(&mut self, days: u32, writes: &WriteHandle) {
        if days == 0
            || self
                .last_prune
                .is_some_and(|last| last.elapsed() < PRUNE_EVERY)
        {
            return;
        }
        self.last_prune = Some(Instant::now());
        let keep = Micros::from_secs(i64::from(days) * SECONDS_PER_DAY);
        let oldest_kept = Timestamp(Timestamp::now().0.saturating_sub(keep.0));
        let (reply, _outcome) = mpsc::channel();
        let forget = Write::Forget {
            range: TimeRange::new(Timestamp(0), oldest_kept),
            app_key: None,
            reply,
        };
        if writes.send(forget).is_err() {
            tracing::warn!("the store writer is gone; nothing was pruned");
        }
    }
}
