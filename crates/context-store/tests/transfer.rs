use context_store::Store;
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, process::Command, time::Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const PASS: &str = "a test-only transfer password";

fn fixture(name: &str) -> Result<PathBuf> {
    let root = std::env::temp_dir().join(format!("transfer-{}-{name}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    Ok(root)
}

#[test]
fn blocked_or_damaged_sources() -> Result {
    let root = fixture("errors")?;
    let store = Store::open_dir(&root)?;
    assert!(Store::migrate_private(&root, PASS, || true).is_err());
    drop(store);
    let key = fs::read(root.join("key"))?;
    fs::write(root.join("key"), "0".repeat(64))?;
    assert!(Store::migrate_private(&root, PASS, || true).is_err());
    assert!(!root.join(".migrating-v1").exists());
    fs::remove_file(root.join("key"))?;
    assert!(Store::migrate_private(&root, PASS, || true).is_err());
    assert!(!root.join("key").exists());
    assert!(!key.is_empty());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn transfer_after_wal_crash_and_canceled_approval() -> Result {
    if let Some(root) = std::env::var_os("MIGRATE_TEST_CHILD") {
        let root = PathBuf::from(root);
        let store = Store::open_dir(&root)?;
        store.connection().execute_batch(
            "PRAGMA wal_autocheckpoint=0;
            INSERT INTO events(kind,t_start,t_end,payload) VALUES('test',1,2,'fixture-98765');
            INSERT INTO deletions(t_start,t_end) VALUES(3,5);",
        )?;
        std::process::exit(34)
    }
    let root = fixture("wal")?;
    if !Store::is_encrypted() {
        drop(Store::open_dir(&root)?);
        assert!(Store::migrate_private(&root, PASS, || true).is_err());
        fs::remove_dir_all(root)?;
        return Ok(());
    }
    let child = Command::new(std::env::current_exe()?)
        .args(["--exact", "transfer_after_wal_crash_and_canceled_approval"])
        .env("MIGRATE_TEST_CHILD", &root)
        .status()?;
    assert_eq!(child.code(), Some(34));
    assert!(root.join("context.db-wal").metadata()?.len() > 0);
    let mut checked = false;
    let result = Store::migrate_private(&root, PASS, || {
        checked = true;
        false
    });
    assert!(checked, "{result:?}");
    assert!(result.is_err());
    assert!(root.join("key").exists() && root.join("context.db").exists());
    assert!(Store::open_dir(&root).is_err());
    assert!(Store::unlock_private(&root, PASS).is_err());
    fs::write(root.join(".migrating-v1/context.db"), b"partial")?;
    Store::migrate_private(&root, PASS, || true)?;
    assert!(!root.join("key").exists() && !root.join("context.db").exists());
    assert!(Store::open_dir(&root).is_err());
    assert!(Store::unlock_private(&root, "different test passphrase").is_err());
    let store = Store::unlock_private(&root, PASS)?;
    assert_eq!(store.count("events")?, 1);
    assert_eq!(store.deletion_revision()?, 1);
    let payload: String = store
        .connection()
        .query_row("SELECT payload FROM events", [], |r| r.get(0))?;
    assert_eq!(payload, "fixture-98765");
    drop(store);
    fs::rename(root.join("private-v1"), root.join(".migrating-v1"))?;
    let stage = root.join(".migrating-v1");
    let bytes = fs::read(stage.join("context.db"))?;
    let replacement = Store::open_dir(&fixture("replacement")?)?;
    let directory = replacement.path().parent().ok_or("no parent")?.to_owned();
    drop(replacement);
    for name in ["context.db", "key"] {
        fs::rename(directory.join(name), root.join(name))?;
    }
    assert!(Store::migrate_private(&root, PASS, || true).is_err());
    assert_eq!(fs::read(stage.join("context.db"))?, bytes);
    fs::remove_file(stage.join("approved"))?;
    fs::rename(root.join("context.db"), stage.join("retired.db"))?;
    assert!(Store::migrate_private(&root, "mistyped recovery password", || true).is_err());
    assert!(stage.join("retired.db").exists() && root.join("key").exists());
    Store::migrate_private(&root, PASS, || false)?;
    assert!(!root.join("private-v1/retired.db").exists());
    fs::remove_dir_all(directory)?;
    Store::unlock_private(&root, PASS)?.integrity_check()?;
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
#[ignore = "encrypted offline benchmark"]
fn benchmark_transfer() -> Result {
    let root = fixture("bench")?;
    let store = Store::open_dir(&root)?;
    let rows = std::env::var("TRANSFER_ROWS").map_or(Ok(10000), |value| value.parse::<i64>())?;
    store.connection().execute("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?1)
        INSERT INTO events(kind,t_start,t_end,payload) SELECT 'test',n,n+1,hex(randomblob(480)) FROM ids",[rows])?;
    drop(store);
    let size = root.join("context.db").metadata()?.len();
    let start = Instant::now();
    Store::migrate_private(&root, PASS, || true)?;
    eprintln!("{rows} rows {size} bytes {:?}", start.elapsed());
    assert_eq!(
        Store::unlock_private(&root, PASS)?.count("events")?,
        u64::try_from(rows)?
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(feature = "sqlcipher")]
#[test]
fn interrupted_rekey_preserves_source() -> Result {
    if let Some(root) = std::env::var_os("TRANSFER_REKEY_CHILD") {
        Store::migrate_private(&PathBuf::from(root), PASS, || false)?;
        return Ok(());
    }
    let root = fixture("interrupted")?;
    let store = Store::open_dir(&root)?;
    store.connection().execute(
        "INSERT INTO events(kind,t_start,t_end,payload) VALUES('test',1,2,hex(zeroblob(1048576)))",
        [],
    )?;
    drop(store);
    let key = fs::read(root.join("key"))?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "interrupted_rekey_preserves_source"])
        .env("TRANSFER_REKEY_CHILD", &root)
        .spawn()?;
    let start = Instant::now();
    while !root.join(".migrating-v1/context.db").exists() {
        if child.try_wait()?.is_some() || start.elapsed().as_secs() > 5 {
            let _ = child.kill();
            let _ = child.wait();
            return Err("copy did not start".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    child.kill()?;
    child.wait()?;
    assert_eq!(fs::read(root.join("key"))?, key);
    assert!(Store::open_dir(&root).is_err());
    assert!(
        Store::migrate_private(&root, PASS, || {
            fs::write(root.join(".migrating-v1/context.db"), b"damaged").is_ok()
        })
        .is_err()
    );
    assert!(root.join("context.db").exists());
    Store::migrate_private(&root, PASS, || true)?;
    assert_eq!(Store::unlock_private(&root, PASS)?.count("events")?, 1);
    fs::remove_dir_all(root)?;
    Ok(())
}
