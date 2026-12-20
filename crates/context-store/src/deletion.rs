//! Persistent fences and derived data share the transaction that removes the source.
use context_core::{SegmentId, TimeRange};
use rusqlite::{Connection, params};

use crate::{StoreError, memory::semantic, queries};

pub(crate) fn fence(
    db: &Connection,
    range: TimeRange,
    app: Option<i64>,
) -> Result<i64, StoreError> {
    if range.start >= range.end {
        return Err(StoreError::Forget("invalid time interval".into()));
    }
    db.execute(
        "INSERT INTO deletions(t_start,t_end,app_id) VALUES (?1,?2,?3)",
        params![range.start.0, range.end.0, app],
    )?;
    let revision = db.last_insert_rowid();
    if app.is_none() && range.start.0 == 0 {
        // An hourly retention fence covers earlier intervals. Keep the newest
        // revision so readers still detect the change after compaction.
        db.execute(
            "DELETE FROM deletions WHERE revision < ?1 AND t_start >= 0 AND t_end <= ?2",
            params![revision, range.end.0],
        )?;
    }
    db.execute("INSERT INTO forgotten_segments(id,revision)
        SELECT id,?4 FROM segments WHERE t_start < ?2 AND (t_end > ?1 OR t_start >= ?1) AND (?3 IS NULL OR app_id=?3)",
        params![range.start.0,range.end.0,app,revision])?;
    db.execute("WITH RECURSIVE affected(id) AS (
        SELECT episode_id FROM segments WHERE id IN (SELECT id FROM forgotten_segments WHERE revision=?1)
        UNION SELECT parent_id FROM episodes JOIN affected ON episodes.id=affected.id
        )
        INSERT OR IGNORE INTO forgotten_episodes SELECT id,?1 FROM affected WHERE id IS NOT NULL",[revision])?;
    db.execute("UPDATE episodes SET title='',summary=NULL,model=NULL WHERE id IN (SELECT id FROM forgotten_episodes WHERE revision=?1)",[revision])?;
    Ok(revision)
}

pub(crate) fn rebuild(db: &Connection) -> Result<(), StoreError> {
    let mut statement=db.prepare("SELECT DISTINCT s.id FROM segments s JOIN mentions m ON m.segment_id=s.id ORDER BY s.t_end,s.id")?;
    let retained = statement
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    // Legacy facts have no reliable source links. Recompute in observation order
    // so a deleted correction cannot keep a surviving older fact expired.
    db.execute_batch("DELETE FROM evidence WHERE memory_kind='fact' AND source_kind='segment';
        DELETE FROM facts WHERE predicate!='note';
        DELETE FROM mentions;
        DELETE FROM entities WHERE id NOT IN (SELECT subject_id FROM facts UNION SELECT object_id FROM facts WHERE object_id IS NOT NULL);
        DELETE FROM working_memory;
        DELETE FROM predictor;")?;
    for id in retained {
        if let Some(row) = queries::segment(db, SegmentId(id.unsigned_abs()))? {
            semantic::learn_from_segment(db, &row.segment)?;
        }
    }
    Ok(())
}
