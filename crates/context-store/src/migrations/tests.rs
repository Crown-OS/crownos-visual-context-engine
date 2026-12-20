use super::{Connection, MIGRATIONS};
use crate::{DATABASE_FILE, Store, load_or_create_key, store::apply_key};
use std::{fs, os::unix::fs::DirBuilderExt};

#[test]
fn private_transfer_upgrades_version_three_and_preserves_events()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("history-v3-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    let key = load_or_create_key(&root)?;
    let legacy = Connection::open(root.join(DATABASE_FILE))?;
    apply_key(&legacy, &key)?;
    for migration in MIGRATIONS.iter().take(3) {
        legacy.execute_batch(migration)?;
    }
    legacy.execute_batch(
        "PRAGMA user_version=3;
         INSERT INTO events(kind,t_start,t_end,payload) VALUES('test',1,2,'legacy');",
    )?;
    drop(legacy);
    let secret = "private history test phrase";
    Store::migrate_private(&root, secret, || true)?;
    let store = Store::unlock_private(&root, secret)?;
    let connection = store.connection();
    let payload: String =
        connection.query_row("SELECT payload FROM events", [], |row| row.get(0))?;
    assert_eq!(payload, "legacy");
    connection.execute("INSERT INTO deletions(t_start,t_end) VALUES(3,5)", [])?;
    assert_eq!(
        connection.execute(
            "INSERT INTO events(kind,t_start,t_end,payload) VALUES('test',3,4,'blocked')",
            []
        )?,
        0
    );
    drop(store);
    fs::remove_dir_all(root)?;
    Ok(())
}
