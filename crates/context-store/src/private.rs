use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::{DATABASE_FILE, KEY_FILE, Store, StoreError};
use rusqlite::{Connection, OpenFlags};

pub(crate) const PRIVATE: &str = "private-v1";

fn location(root: &Path) -> Result<PathBuf, StoreError> {
    if !Store::is_encrypted() || !root.is_absolute() || crate::transfer::pending(root) {
        return Err(StoreError::Private);
    }
    for name in [
        DATABASE_FILE,
        KEY_FILE,
        "context.db-wal",
        "context.db-shm",
        "context.db-journal",
    ] {
        let path = root.join(name);
        if path.is_symlink() || path.try_exists().unwrap_or(true) {
            return Err(StoreError::Private);
        }
    }
    Ok(root.join(PRIVATE))
}

pub(crate) fn check_mode(path: &Path, directory: bool) -> Result<(), StoreError> {
    let metadata = path.symlink_metadata().map_err(|_| StoreError::Private)?;
    if (directory && !metadata.is_dir())
        || (!directory && (!metadata.is_file() || metadata.nlink() != 1))
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
    {
        return Err(StoreError::Private);
    }
    Ok(())
}

pub(crate) fn check_secret(secret: &str) -> Result<(), StoreError> {
    if !(12..=1024).contains(&secret.len())
        || secret.trim().is_empty()
        || secret.chars().any(char::is_control)
        || secret.starts_with("x'")
        || secret.starts_with("X'")
    {
        return Err(StoreError::Private);
    }
    Ok(())
}

fn unlock(directory: &Path, secret: &str, initial: bool) -> Result<Store, StoreError> {
    check_secret(secret)?;
    check_mode(directory, true)?;
    let path = directory.join(DATABASE_FILE);
    check_mode(&path, false)?;
    if !initial && path.metadata().map_err(|_| StoreError::Private)?.len() == 0 {
        return Err(StoreError::Private);
    }
    let connection = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection
        .pragma_update(None, "key", secret)
        .map_err(|_| StoreError::Private)?;
    let version: String = connection
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .map_err(|_| StoreError::Private)?;
    if version.is_empty() {
        return Err(StoreError::Private);
    }
    connection.execute_batch(
        "PRAGMA cipher_memory_security=ON; PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON;",
    )?;
    if !initial {
        connection
            .query_row("SELECT MAX(revision) FROM deletions", [], |_| Ok(()))
            .map_err(|_| StoreError::Private)?;
    }
    Store::configure(connection, &path)
}

impl Store {
    /// Create a separate SQLCipher store once. Never replace a missing key or legacy database.
    ///
    /// # Errors
    ///
    /// Refuses weak or raw keys, an existing generation and unencrypted builds.
    pub fn create_private(root: &Path, secret: &str) -> Result<Self, StoreError> {
        check_secret(secret)?;
        let directory = location(root)?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .map_err(|_| StoreError::Private)?;
        check_mode(root, true)?;
        DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .map_err(|_| StoreError::Private)?;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(directory.join(DATABASE_FILE))
            .map_err(|_| StoreError::Private)?;
        let store = unlock(&directory, secret, true)?;
        store.integrity_check()?;
        Ok(store)
    }

    /// Unlock an existing SQLCipher store without creating files on a missing path.
    ///
    /// # Errors
    ///
    /// Fails closed on an incorrect passphrase, legacy files or a missing schema.
    pub fn unlock_private(root: &Path, secret: &str) -> Result<Self, StoreError> {
        check_mode(root, true)?;
        unlock(&location(root)?, secret, false)
    }
}
