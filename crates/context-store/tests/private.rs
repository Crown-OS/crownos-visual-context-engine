use context_store::{Store, StoreError};
use std::{fs, path::PathBuf, time::Instant};

const TEST_SECRET: &str = "test-only-'redacted'-phrase";
fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("history-{}-{name}", std::process::id()))
}

#[test]
fn no_legacy_fallback_or_silent_replacement() -> Result<(), Box<dyn std::error::Error>> {
    let root = scratch("legacy");
    let old = Store::open_dir(&root)?;
    let key = fs::read(root.join("key"))?;
    assert!(Store::create_private(&root, TEST_SECRET).is_err());
    assert!(Store::unlock_private(&root, TEST_SECRET).is_err());
    assert_eq!(fs::read(root.join("key"))?, key);
    assert!(!root.join("private-v1").exists());
    drop(old);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn private_history_requires_sqlcipher_and_a_fresh_generation()
-> Result<(), Box<dyn std::error::Error>> {
    let root = scratch("private");
    assert!(Store::unlock_private(&root, TEST_SECRET).is_err());
    assert!(!root.exists());
    for invalid in ["", "short", "x'0000000000000000000000000000000000'"] {
        assert!(Store::create_private(&root, invalid).is_err());
    }
    let started = Instant::now();
    if !Store::is_encrypted() {
        assert!(Store::create_private(&root, TEST_SECRET).is_err());
        assert!(!root.exists());
        return Ok(());
    }
    let store = Store::create_private(&root, TEST_SECRET)?;
    eprintln!("initialize {:?}", started.elapsed());
    let path = store.path().to_owned();
    store.connection().execute(
        "INSERT INTO events(kind,t_start,t_end,payload) VALUES('probe',1,2,'private-canary')",
        [],
    )?;
    drop(store);
    let bytes = fs::read(&path)?;
    assert!(!bytes.starts_with(b"SQLite format"));
    assert!(!bytes.windows(14).any(|w| w == b"private-canary"));
    assert!(matches!(
        Store::unlock_private(&root, "another wrong phrase"),
        Err(StoreError::Private)
    ));
    assert_eq!(bytes, fs::read(&path)?);
    assert!(Store::create_private(&root, TEST_SECRET).is_err());
    assert!(Store::open_dir(&root).is_err());
    assert!(!root.join("key").exists());
    let started = Instant::now();
    let store = Store::unlock_private(&root, TEST_SECRET)?;
    eprintln!("unlock {:?}", started.elapsed());
    assert_eq!(store.count("events")?, 1);
    drop(store);
    let other = scratch("other");
    let second = Store::create_private(&other, TEST_SECRET)?;
    let salt = fs::read(second.path())?;
    assert_ne!(salt.get(..16), bytes.get(..16));
    drop(second);
    fs::write(path, b"corrupt")?;
    assert!(Store::unlock_private(&root, TEST_SECRET).is_err());
    fs::remove_dir_all(root)?;
    fs::remove_dir_all(other)?;
    Ok(())
}
