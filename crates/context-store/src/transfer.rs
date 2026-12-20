//! A staged copy is disposable until the user approves retirement. Once the
//! legacy database is gone only the verified copy can complete the transfer.
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use zeroize::Zeroizing;

use crate::private::{PRIVATE, check_mode, check_secret};
use crate::{DATABASE_FILE, KEY_FILE, Store, StoreError, migrations, store::apply_key};

const STAGE: &str = ".migrating-v1";
const APPROVED: &str = "approved";
const RETIRED: &str = "retired.db";
const SIDE_FILES: [&str; 3] = ["context.db-journal", "context.db-shm", "context.db-wal"];

pub(crate) fn pending(root: &Path) -> bool {
    let path = root.join(STAGE);
    path.is_symlink() || path.try_exists().unwrap_or(true)
}

fn io<T>(result: std::io::Result<T>) -> Result<T, StoreError> {
    result.map_err(|_| StoreError::Private)
}

fn sync(path: &Path) -> Result<(), StoreError> {
    io(io(File::open(path))?.sync_all())
}

fn file_present(path: &Path) -> Result<bool, StoreError> {
    if path.is_symlink() {
        return Err(StoreError::Private);
    }
    if !io(path.try_exists())? {
        return Ok(false);
    }
    let metadata = io(path.metadata())?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(StoreError::Private);
    }
    Ok(true)
}

fn connect(path: &Path) -> Result<Connection, StoreError> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

fn inventory(db: &Connection) -> Result<Vec<(String, i64)>, StoreError> {
    let check: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(StoreError::Private);
    }
    let mut statement =
        db.prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name")?;
    let mut counts = Vec::new();
    for table in statement.query_map([], |row| row.get::<_, String>(0))? {
        let table = table?;
        let sql = format!("SELECT count(*) FROM \"{}\"", table.replace('"', "\"\""));
        counts.push((table, db.query_row(&sql, [], |row| row.get(0))?));
    }
    Ok(counts)
}

fn verified(path: &Path, secret: &str) -> Result<Connection, StoreError> {
    check_mode(path, false)?;
    let db = connect(path)?;
    db.pragma_update(None, "key", secret)
        .map_err(|_| StoreError::Private)?;
    db.execute_batch("PRAGMA cipher_memory_security=ON; PRAGMA temp_store=MEMORY;")?;
    db.query_row("SELECT MAX(revision) FROM deletions", [], |_| Ok(()))
        .map_err(|_| StoreError::Private)?;
    Ok(db)
}

struct Snapshot {
    _source: Connection,
    input: File,
    counts: Vec<(String, i64)>,
}

fn prepare_stage(root: &Path, stage: &Path) -> Result<(), StoreError> {
    if !pending(root) {
        io(fs::DirBuilder::new().mode(0o700).create(stage))?;
        sync(root)?;
    }
    check_mode(stage, true)?;
    let owner = stage.join("transfer.lock");
    if io(fs::read_dir(stage))?.next().is_none() {
        let file = io(OpenOptions::new()
            .mode(0o600)
            .create_new(true)
            .write(true)
            .open(&owner))?;
        io(file.sync_all())?;
        sync(stage)?;
    }
    check_mode(&owner, false)?;
    if file_present(&stage.join(APPROVED))? || file_present(&stage.join(RETIRED))? {
        return Err(StoreError::Private);
    }
    for name in [
        "context.db-journal",
        "context.db-wal",
        "context.db-shm",
        DATABASE_FILE,
    ] {
        let part = stage.join(name);
        if file_present(&part)? {
            io(fs::remove_file(part))?;
        }
    }
    sync(stage)
}

fn stage_copy(root: &Path, stage: &Path, secret: &str) -> Result<Snapshot, StoreError> {
    let path = root.join(DATABASE_FILE);
    let key_path = root.join(KEY_FILE);
    check_mode(&key_path, false)?;
    let raw = Zeroizing::new(io(fs::read_to_string(key_path))?);
    let key = raw.trim();
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StoreError::Private);
    }
    // Keep the input descriptor open until after the SQLite lock is released.
    let mut input = io(File::open(&path))?;
    let source = connect(&path)?;
    apply_key(&source, key)?;
    source.prepare("SELECT t_start FROM events LIMIT 0")?;
    let mode: String = source.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    if mode != "delete" {
        return Err(StoreError::Private);
    }
    source.execute_batch("PRAGMA temp_store=MEMORY; BEGIN EXCLUSIVE;")?;
    let counts = inventory(&source)?;
    for name in SIDE_FILES {
        if file_present(&root.join(name))? {
            return Err(StoreError::Private);
        }
    }
    prepare_stage(root, stage)?;
    let copy = stage.join(DATABASE_FILE);
    let mut output = io(OpenOptions::new()
        .mode(0o600)
        .create_new(true)
        .write(true)
        .open(&copy))?;
    io(std::io::copy(&mut input, &mut output))?;
    io(output.sync_all())?;
    drop(output);
    let target = connect(&copy)?;
    apply_key(&target, key)?;
    target
        .pragma_update(None, "rekey", secret)
        .map_err(|_| StoreError::Private)?;
    drop(target);
    let target = connect(&copy)?;
    target
        .pragma_update(None, "key", secret)
        .map_err(|_| StoreError::Private)?;
    target.execute_batch("PRAGMA cipher_memory_security=ON; PRAGMA temp_store=MEMORY;")?;
    if inventory(&target)? != counts {
        return Err(StoreError::Private);
    }
    migrations::migrate(&target)?;
    drop(target);
    let upgraded = inventory(&verified(&copy, secret)?)?;
    if !counts.iter().all(|entry| upgraded.contains(entry)) {
        return Err(StoreError::Private);
    }
    sync(&copy)?;
    sync(stage)?;
    Ok(Snapshot {
        input,
        _source: source,
        counts: upgraded,
    })
}

impl Store {
    /// Move an offline legacy database into a new private generation. Call
    /// approve only after the copy opens with the passphrase and matches.
    /// A refusal leaves the migration pending. Retry with the same directory.
    ///
    /// # Errors
    ///
    /// Refuses concurrent clients, missing keys, corrupt files or conflicting stores.
    pub fn migrate_private(
        root: &Path,
        secret: &str,
        approve: impl FnOnce() -> bool,
    ) -> Result<(), StoreError> {
        check_secret(secret)?;
        if !Self::is_encrypted() || !root.is_absolute() {
            return Err(StoreError::Private);
        }
        check_mode(root, true)?;
        let lock = io(File::open(root))?;
        lock.try_lock().map_err(|_| StoreError::Private)?;
        let stage = root.join(STAGE);
        let final_dir = root.join(PRIVATE);
        if final_dir.is_symlink() || io(final_dir.try_exists())? {
            return Err(StoreError::Private);
        }
        let source = root.join(DATABASE_FILE);
        let marker = stage.join(APPROVED);
        let retired = stage.join(RETIRED);
        if pending(root) {
            check_mode(&stage, true)?;
        }
        let ready = file_present(&marker)? || file_present(&retired)?;
        for name in SIDE_FILES {
            if file_present(&root.join(name))? && ready {
                return Err(StoreError::Private);
            }
        }
        if ready {
            // Never destroy the approved copy if an old client recreated a database.
            if file_present(&source)? {
                return Err(StoreError::Private);
            }
            inventory(&verified(&stage.join(DATABASE_FILE), secret)?)?;
        } else {
            if !file_present(&source)? {
                return Err(StoreError::Private);
            }
            let snapshot = stage_copy(root, &stage, secret)?;
            if !approve() {
                return Err(StoreError::Private);
            }
            let current = io(source.symlink_metadata())?;
            let original = io(snapshot.input.metadata())?;
            if current.dev() != original.dev()
                || current.ino() != original.ino()
                || inventory(&verified(&stage.join(DATABASE_FILE), secret)?)? != snapshot.counts
                || file_present(&retired)?
                || file_present(&marker)?
            {
                return Err(StoreError::Private);
            }
            // The rename itself records approval. A crash cannot leave an approved
            // transfer indistinguishable from a disposable partial copy.
            io(fs::rename(&source, &retired))?;
            sync(&stage)?;
            sync(root)?;
        }
        if !file_present(&marker)? {
            let consent = io(OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&marker))?;
            io(consent.sync_all())?;
            sync(&stage)?;
        }
        if file_present(&source)? {
            return Err(StoreError::Private);
        }
        if file_present(&retired)? {
            io(fs::remove_file(&retired))?;
            sync(&stage)?;
        }
        let key = root.join(KEY_FILE);
        if file_present(&key)? {
            io(fs::remove_file(key))?;
        }
        sync(root)?;
        io(fs::rename(&stage, final_dir))?;
        sync(root)
    }
}
