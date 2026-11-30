//! The snapshot of the next-action model, so a restart keeps what it learned.

use context_core::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};

use crate::store::StoreError;

pub(crate) fn save_predictor(
    connection: &Connection,
    snapshot: &[u8],
    t: Timestamp,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO predictor(id, snapshot, t) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET snapshot = excluded.snapshot, t = excluded.t",
        params![snapshot, t.0],
    )?;
    Ok(())
}

pub(crate) fn load_predictor(connection: &Connection) -> Result<Option<Vec<u8>>, StoreError> {
    Ok(connection
        .query_row("SELECT snapshot FROM predictor WHERE id = 1", [], |row| {
            row.get(0)
        })
        .optional()?)
}
