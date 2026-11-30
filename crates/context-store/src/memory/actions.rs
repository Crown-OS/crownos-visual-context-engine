//! The user's actions as closed symbols, with one second of resolution.

use context_core::{TimeRange, Timestamp};
use rusqlite::{Connection, params};

use crate::queries::app_id_of;
use crate::store::StoreError;

/// One stored action. `action` is the symbol in the form the engine writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRow {
    pub t: Timestamp,
    pub action: String,
    pub project: Option<String>,
}

const MICROS_PER_SECOND: i64 = 1_000_000;

pub(crate) fn insert_action(
    connection: &Connection,
    row: &ActionRow,
    app_key: Option<&str>,
) -> Result<(), StoreError> {
    let app_id = match app_key {
        Some(key) => app_id_of(connection, key)?,
        None => None,
    };
    let whole_second = row.t.0 - row.t.0.rem_euclid(MICROS_PER_SECOND);
    connection
        .prepare_cached("INSERT INTO actions(t, action, app_id, project) VALUES (?1, ?2, ?3, ?4)")?
        .execute(params![whole_second, row.action, app_id, row.project])?;
    Ok(())
}

pub(crate) fn actions_between(
    connection: &Connection,
    range: TimeRange,
) -> Result<Vec<ActionRow>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT t, action, project FROM actions WHERE t >= ?1 AND t < ?2 ORDER BY t, id",
    )?;
    let rows = statement
        .query_map(params![range.start.0, range.end.0], |row| {
            Ok(ActionRow {
                t: Timestamp(row.get(0)?),
                action: row.get(1)?,
                project: row.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

pub(crate) fn forget_actions(
    connection: &Connection,
    range: TimeRange,
    app_id: Option<i64>,
) -> Result<u64, StoreError> {
    Ok(connection.execute(
        "DELETE FROM actions WHERE t >= ?1 AND t < ?2 AND (?3 IS NULL OR app_id = ?3)",
        params![range.start.0, range.end.0, app_id],
    )? as u64)
}
