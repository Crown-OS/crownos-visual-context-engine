//! Procedures mined from the action log each night: the steps, their support and the state the
//! user gave them.

use context_core::Timestamp;
use rusqlite::{Connection, params};

use crate::store::StoreError;

#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureRow {
    /// The steps as JSON, in the form the miner writes them.
    pub steps: String,
    pub support: u32,
    pub days: u32,
    pub confidence: f32,
    pub first_seen: Timestamp,
    pub last_seen: Timestamp,
}

/// Stores a night's procedures. A procedure seen before keeps its state and name; one that the
/// night did not find again stays, so its decay is the miner's choice, not the store's.
pub(crate) fn upsert_procedures(
    connection: &Connection,
    procedures: &[ProcedureRow],
) -> Result<(), StoreError> {
    let mut statement = connection.prepare_cached(
        "INSERT INTO procedures(steps, support, days, confidence, first_seen, last_seen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(steps) DO UPDATE SET support = excluded.support, days = excluded.days,
            confidence = excluded.confidence, last_seen = excluded.last_seen",
    )?;
    for procedure in procedures {
        statement.execute(params![
            procedure.steps,
            procedure.support,
            procedure.days,
            procedure.confidence,
            procedure.first_seen.0,
            procedure.last_seen.0
        ])?;
    }
    Ok(())
}

pub(crate) fn procedures(connection: &Connection) -> Result<Vec<ProcedureRow>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT steps, support, days, confidence, first_seen, last_seen FROM procedures
         WHERE state != 'dismissed' ORDER BY confidence DESC",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok(ProcedureRow {
                steps: row.get(0)?,
                support: row.get(1)?,
                days: row.get(2)?,
                confidence: row.get(3)?,
                first_seen: Timestamp(row.get(4)?),
                last_seen: Timestamp(row.get(5)?),
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}
