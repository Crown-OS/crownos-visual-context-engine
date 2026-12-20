//! Run before resume and then on the API thread so reads cannot race cache eviction.
use context_core::{Micros, TimeRange, Timestamp};
use context_store::{ForgetOutcome, StoreError, WriteHandle};
use tokio::time::{Duration, Instant, Interval, MissedTickBehavior};

const HOUR: Duration = Duration::from_secs(3600);
const DAY: i64 = 86_400;

pub(crate) fn timer() -> Interval {
    let mut interval = tokio::time::interval_at(Instant::now() + HOUR, HOUR);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    interval
}

pub(crate) fn prune(days: u32, now: Timestamp, writes: &WriteHandle) -> Result<bool, StoreError> {
    let cutoff = now
        .0
        .saturating_sub(i64::from(days).saturating_mul(Micros::from_secs(DAY).0));
    if days == 0 || cutoff <= 0 {
        return Ok(false);
    }
    let expired = writes.forget(TimeRange::new(Timestamp(0), Timestamp(cutoff)), None)?;
    Ok(expired != ForgetOutcome::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use context_store::{Store, Writer};

    #[test]
    fn expiry_before_resume_and_next_hour() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("retention-{}", std::process::id()));
        let reader = Store::open_dir(&root)?;
        let writer = Writer::spawn(Store::open_dir(&root)?)?;
        let writes = writer.handle();
        let day = Micros::from_secs(DAY).0;
        for time in [day, day * 2, day * 3] {
            reader.connection().execute(
                "INSERT INTO events(kind,t_start,t_end,payload) VALUES('probe',?1,?1,'test')",
                [time],
            )?;
        }
        let now = Timestamp(32 * day);
        assert!(!prune(0, now, &writes)?);
        assert!(!prune(u32::MAX, now, &writes)?);
        assert_eq!(reader.count("events")?, 3);
        assert!(prune(30, now, &writes)?);
        assert_eq!(reader.count("events")?, 2);
        let revision = reader.deletion_revision()?;
        assert!(prune(30, Timestamp(now.0 + day / 24), &writes)?);
        assert_eq!(reader.count("events")?, 1);
        assert!(reader.deletion_revision()? > revision);
        let fences: i64 =
            reader
                .connection()
                .query_row("SELECT COUNT(*) FROM deletions", [], |row| row.get(0))?;
        assert_eq!(fences, 1);
        assert!(!prune(30, Timestamp(now.0 + day / 24), &writes)?);
        drop(writes);
        drop(writer);
        drop(reader);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
