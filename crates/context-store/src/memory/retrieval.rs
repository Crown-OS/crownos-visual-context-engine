//! What retrieval reads and writes: segment vectors, the text a segment is embedded from, and
//! the newest lines of a segment for the context pack.

use context_core::SegmentId;
use rusqlite::{Connection, OptionalExtension, params};

use crate::store::StoreError;

/// More text than an embedding of one segment needs.
const MAX_DOCUMENT_CHARS: usize = 2_000;
const MAX_DOCUMENT_LINES: u32 = 40;

pub(crate) fn insert_vector(
    connection: &Connection,
    segment: SegmentId,
    space: &str,
    bits: &[u8],
    int8: &[u8],
) -> Result<(), StoreError> {
    connection
        .prepare_cached(
            "INSERT INTO segment_vectors(segment_id, space, bits, int8) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(segment_id) DO UPDATE SET space = excluded.space, bits = excluded.bits,
                int8 = excluded.int8",
        )?
        .execute(params![segment.0 as i64, space, bits, int8])?;
    Ok(())
}

pub(crate) fn vector_bits(
    connection: &Connection,
    space: &str,
) -> Result<Vec<(i64, Vec<u8>)>, StoreError> {
    let mut statement = connection
        .prepare_cached("SELECT segment_id, bits FROM segment_vectors WHERE space = ?1")?;
    let rows = statement
        .query_map([space], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

pub(crate) fn vector_int8(
    connection: &Connection,
    segment: i64,
    space: &str,
) -> Result<Option<Vec<u8>>, StoreError> {
    Ok(connection
        .prepare_cached("SELECT int8 FROM segment_vectors WHERE segment_id = ?1 AND space = ?2")?
        .query_row(params![segment, space], |row| row.get(0))
        .optional()?)
}

/// The text a segment is embedded from: its title, its document, and its first lines.
pub(crate) fn segment_document(
    connection: &Connection,
    segment: SegmentId,
) -> Result<Option<String>, StoreError> {
    let head: Option<(String, String)> = connection
        .prepare_cached("SELECT title, doc_key FROM segments WHERE id = ?1")?
        .query_row([segment.0 as i64], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((title, doc_key)) = head else {
        return Ok(None);
    };
    let mut document = format!("{title}\n{doc_key}");
    let mut statement = connection.prepare_cached(
        "SELECT text FROM text_lines WHERE segment_id = ?1 ORDER BY t_first LIMIT ?2",
    )?;
    let lines = statement.query_map(params![segment.0 as i64, MAX_DOCUMENT_LINES], |row| {
        row.get::<_, String>(0)
    })?;
    for line in lines {
        let line = line?;
        if document.len() + line.len() + 1 > MAX_DOCUMENT_CHARS {
            break;
        }
        document.push('\n');
        document.push_str(&line);
    }
    Ok(Some(document))
}

/// The newest `count` lines of a segment, newest first, with their source.
pub(crate) fn latest_lines(
    connection: &Connection,
    segment: SegmentId,
    count: u32,
) -> Result<Vec<(String, String)>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT source, text FROM text_lines WHERE segment_id = ?1 ORDER BY t_last DESC LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![segment.0 as i64, count], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Earlier segments of the same document, newest first, without `excluded`.
pub(crate) fn segments_of_document(
    connection: &Connection,
    doc_key: &str,
    excluded: SegmentId,
    count: u32,
) -> Result<Vec<i64>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT id FROM segments WHERE doc_key = ?1 AND id != ?2 ORDER BY t_end DESC LIMIT ?3",
    )?;
    let rows = statement
        .query_map(params![doc_key, excluded.0 as i64, count], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}
