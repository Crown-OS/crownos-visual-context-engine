use std::path::{Path, PathBuf};

use context_core::{Episode, SegmentId, TimeRange, Timestamp};
use rusqlite::{Connection, OpenFlags};

use crate::key::{KeyError, load_or_create_key};
use crate::migrations;
use crate::queries::{self, EventRow, ResumePoint, SegmentRow, TextHit};

pub const DATABASE_FILE: &str = "context.db";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("private history is unavailable")]
    Private,
    #[error("database needs a newer build")]
    NewerSchema,
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error("cannot encode a payload: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("the writer thread is gone")]
    WriterGone,
    #[error("write batch failed: {0}")]
    Batch(String),
    #[error("forget failed: {0}")]
    Forget(String),
}

/// One connection to the store. The daemon holds one for the writer thread and one or two for
/// reads; the CLI opens its own.
#[derive(Debug)]
pub struct Store {
    connection: Connection,
    path: PathBuf,
    _legacy_lock: Option<std::fs::File>,
}

impl Store {
    /// Opens or creates the database under `state_dir`, with the key kept beside it.
    ///
    /// # Errors
    ///
    /// Fails when the key cannot be read or made, or the database cannot be opened or migrated.
    pub fn open_dir(state_dir: &Path) -> Result<Self, StoreError> {
        std::fs::create_dir_all(state_dir).map_err(|_| StoreError::Private)?;
        let lock = std::fs::File::open(state_dir).map_err(|_| StoreError::Private)?;
        lock.try_lock_shared().map_err(|_| StoreError::Private)?;
        if crate::transfer::pending(state_dir)
            || state_dir.join("private-v1").try_exists().unwrap_or(true)
        {
            return Err(StoreError::Private);
        }
        let key = load_or_create_key(state_dir)?;
        let mut store = Self::open(&state_dir.join(DATABASE_FILE), &key)?;
        store._legacy_lock = Some(lock);
        Ok(store)
    }

    /// Opens `path` with `key` (64 hex characters), creating and migrating as needed.
    ///
    /// # Errors
    ///
    /// Fails when the key is wrong for an existing database.
    pub fn open(path: &Path, key: &str) -> Result<Self, StoreError> {
        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(KeyError::Invalid.into());
        }
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?;
        apply_key(&connection, key)?;
        Self::configure(connection, path)
    }

    pub(crate) fn configure(connection: Connection, path: &Path) -> Result<Self, StoreError> {
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        migrations::migrate(&connection)?;
        Ok(Self {
            connection,
            path: path.to_owned(),
            _legacy_lock: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    pub(crate) const fn connection_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }

    /// Monotonic revision of the last committed deletion.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn deletion_revision(&self) -> Result<u64, StoreError> {
        let revision: i64 = self.connection.query_row(
            "SELECT COALESCE(MAX(revision),0) FROM deletions",
            [],
            |row| row.get(0),
        )?;
        Ok(revision.unsigned_abs())
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn schema_version(&self) -> Result<usize, StoreError> {
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Ok(usize::try_from(version).unwrap_or(0))
    }

    pub const fn current_schema_version() -> usize {
        migrations::CURRENT_VERSION
    }

    /// Whether the file's pages are encrypted by this build.
    pub const fn is_encrypted() -> bool {
        cfg!(feature = "sqlcipher")
    }
}

#[cfg(feature = "sqlcipher")]
pub(crate) fn apply_key(connection: &Connection, key: &str) -> Result<(), StoreError> {
    connection.pragma_update(None, "key", format!("\"x'{key}'\""))?;
    connection.pragma_update(None, "cipher_memory_security", "ON")?;
    // Touching the schema is what makes a wrong key fail here rather than at the first query.
    match connection.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())) {
        Err(error) if error.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) => {
            return Err(KeyError::Invalid.into());
        }
        result => result?,
    }
    Ok(())
}

#[cfg(not(feature = "sqlcipher"))]
pub(crate) fn apply_key(_connection: &Connection, _key: &str) -> Result<(), StoreError> {
    Ok(())
}

impl Store {
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn events_between(
        &self,
        range: TimeRange,
        limit: u32,
    ) -> Result<Vec<EventRow>, StoreError> {
        queries::events_between(&self.connection, range, limit)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn segments_between(
        &self,
        range: TimeRange,
        app_key: Option<&str>,
        min_importance: f32,
    ) -> Result<Vec<SegmentRow>, StoreError> {
        queries::segments_between(&self.connection, range, app_key, min_importance)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn segment(&self, id: SegmentId) -> Result<Option<SegmentRow>, StoreError> {
        queries::segment(&self.connection, id)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn episodes_between(&self, range: TimeRange) -> Result<Vec<Episode>, StoreError> {
        queries::episodes_between(&self.connection, range)
    }

    /// Lines whose text matches every word of `query`, best first.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn search_text(&self, query: &str, limit: u32) -> Result<Vec<TextHit>, StoreError> {
        self.search_text_in(query, limit, None, None)
    }

    /// Filter by app and time before limiting the ranked results.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn search_text_in(
        &self,
        query: &str,
        limit: u32,
        range: Option<TimeRange>,
        app: Option<&str>,
    ) -> Result<Vec<TextHit>, StoreError> {
        queries::search_text(&self.connection, query, limit, range, app)
    }

    /// Segments whose url, path or title contains `query`.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn search_locators(&self, query: &str, limit: u32) -> Result<Vec<SegmentId>, StoreError> {
        self.search_locators_in(query, limit, None, None)
    }

    /// Filter by app and time before limiting the ranked results.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn search_locators_in(
        &self,
        query: &str,
        limit: u32,
        range: Option<TimeRange>,
        app: Option<&str>,
    ) -> Result<Vec<SegmentId>, StoreError> {
        queries::search_locators(&self.connection, query, limit, range, app)
    }

    /// Call once at start, before the writer writes a segment.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn resume_point(&self) -> Result<ResumePoint, StoreError> {
        queries::resume_point(&self.connection)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn load_working_memory(&self) -> Result<Option<(Vec<u8>, Timestamp)>, StoreError> {
        queries::load_working_memory(&self.connection)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn actions_between(&self, range: TimeRange) -> Result<Vec<crate::ActionRow>, StoreError> {
        crate::memory::actions::actions_between(&self.connection, range)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn preferences_in(
        &self,
        context_key: &str,
        now: Timestamp,
    ) -> Result<Vec<(String, crate::Preference)>, StoreError> {
        crate::memory::preferences::preferences_in(&self.connection, context_key, now)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn procedures(&self) -> Result<Vec<crate::ProcedureRow>, StoreError> {
        crate::memory::procedures::procedures(&self.connection)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn load_predictor(&self) -> Result<Option<Vec<u8>>, StoreError> {
        crate::memory::predictor::load_predictor(&self.connection)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn vector_bits(&self, space: &str) -> Result<Vec<(i64, Vec<u8>)>, StoreError> {
        crate::memory::retrieval::vector_bits(&self.connection, space)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn vector_int8(&self, segment: i64, space: &str) -> Result<Option<Vec<u8>>, StoreError> {
        crate::memory::retrieval::vector_int8(&self.connection, segment, space)
    }

    /// The text a segment is embedded from.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn segment_document(&self, segment: SegmentId) -> Result<Option<String>, StoreError> {
        crate::memory::retrieval::segment_document(&self.connection, segment)
    }

    /// The newest lines of a segment as `(source, text)`, newest first.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn latest_lines(
        &self,
        segment: SegmentId,
        count: u32,
    ) -> Result<Vec<(String, String)>, StoreError> {
        crate::memory::retrieval::latest_lines(&self.connection, segment, count)
    }

    /// # Errors
    ///
    /// Fails on a database error.
    pub fn segments_of_document(
        &self,
        doc_key: &str,
        excluded: SegmentId,
        count: u32,
    ) -> Result<Vec<i64>, StoreError> {
        crate::memory::retrieval::segments_of_document(&self.connection, doc_key, excluded, count)
    }

    /// The live facts about `subject`, most sure first.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn facts_about(
        &self,
        subject: &context_semantic::EntityName,
        limit: u32,
    ) -> Result<Vec<crate::FactRow>, StoreError> {
        crate::memory::semantic::facts_about(&self.connection, subject, limit)
    }

    /// Rows in one of the engine's tables, for status and tests.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub fn count(&self, table: &str) -> Result<u64, StoreError> {
        queries::count(&self.connection, table)
    }

    /// Checks the pages and the index structure.
    ///
    /// # Errors
    ///
    /// Fails when the database is damaged.
    pub fn integrity_check(&self) -> Result<(), StoreError> {
        let verdict: String = self
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if verdict == "ok" {
            Ok(())
        } else {
            Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                Some(verdict),
            )))
        }
    }
}
