use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use anyhow::{Result, ensure};
use context_store::Store;
use zeroize::Zeroizing;

pub(crate) fn guard(events: Receiver<bool>, migrating: bool) -> Result<()> {
    ensure!(
        events.recv_timeout(Duration::from_secs(5)) == Ok(true),
        "private history needs an unlocked compositor and engine scope"
    );
    std::thread::Builder::new()
        .name("history-lock".into())
        .spawn(move || {
            // Do not wait for inference or an outstanding SQLCipher transaction.
            // Process exit closes every handle. WAL recovery runs on the next unlock.
            if events.recv().is_ok() {
                std::process::exit(i32::from(migrating));
            }
        })?;
    Ok(())
}

fn dialog() -> Command {
    let mut command = Command::new("/usr/bin/setpriv");
    command
        .args(["--pdeathsig", "KILL", "/usr/bin/zenity"])
        .arg("--timeout=60")
        .env("GDK_BACKEND", "wayland")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn password(title: &str) -> Result<Zeroizing<Vec<u8>>> {
    let output = dialog().args(["--password", "--title", title]).output()?;
    let mut bytes = Zeroizing::new(output.stdout);
    ensure!(
        output.status.success() && bytes.pop() == Some(b'\n'),
        "unlock canceled"
    );
    Ok(bytes)
}

fn passphrase(initialize: bool) -> Result<Zeroizing<Vec<u8>>> {
    let first = if initialize {
        let first = password("Create history passphrase (12+ bytes). Loss prevents recovery.")?;
        ensure!(
            first == password("Confirm history passphrase")?,
            "passphrases differ"
        );
        first
    } else {
        password("Unlock CrownOS private history")?
    };
    Ok(first)
}

pub(crate) fn migrate(root: &Path) -> Result<()> {
    let first = passphrase(true)?;
    let secret = std::str::from_utf8(&first).map_err(|_| anyhow::anyhow!("invalid passphrase"))?;
    let mut declined = false;
    let outcome = Store::migrate_private(root, secret, || {
        let message = format!(
            "Verified the encrypted copy in {}. Remove the legacy database and key? \
             The new passphrase will be required for access. This cannot be undone.",
            root.display()
        );
        declined = !dialog()
            .args([
                "--question",
                "--no-markup",
                "--default-cancel",
                "--title=Replace local history?",
                "--ok-label=Remove legacy copy",
                "--cancel-label=Leave closed",
                "--text",
                &message,
            ])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        !declined
    });
    ensure!(
        !declined,
        "migration paused, original retained. Run --migrate-private-history to resume"
    );
    outcome?;
    Ok(())
}

pub(crate) fn open(root: &Path, initialize: bool) -> Result<[Store; 4]> {
    let first = passphrase(initialize)?;
    let secret = std::str::from_utf8(&first).map_err(|_| anyhow::anyhow!("invalid passphrase"))?;
    connections(root, initialize, secret)
}

fn connections(root: &Path, initialize: bool, secret: &str) -> Result<[Store; 4]> {
    let unlock = || Store::unlock_private(root, secret);
    let reader = if initialize {
        Store::create_private(root, secret)?
    } else {
        unlock()?
    };
    Ok([reader, unlock()?, unlock()?, unlock()?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    #[test]
    fn refuse_locked_and_disconnected_startup() -> Result<()> {
        let (events, receiver) = mpsc::channel();
        events.send(false)?;
        assert!(guard(receiver, false).is_err());
        drop(events);
        let (_, closed) = mpsc::channel();
        assert!(guard(closed, false).is_err());
        Ok(())
    }

    #[test]
    fn four_connections_share_private_history() -> Result<()> {
        let root = std::env::temp_dir().join(format!("history-workers-{}", std::process::id()));
        let start = Instant::now();
        let stores = connections(&root, true, "test-only private session")?;
        eprintln!("initialize four connections {:?}", start.elapsed());
        stores[1].connection().execute(
            "INSERT INTO events(kind,t_start,t_end,payload) VALUES('probe',1,2,'test')",
            [],
        )?;
        for store in &stores {
            assert_eq!(store.count("events")?, 1);
        }
        drop(stores);
        assert!(!root.join("key").exists());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    #[ignore = "isolated subprocess timing"]
    fn session_exit_latency() -> Result<()> {
        use std::io::{BufRead, Write};
        if std::env::var_os("HISTORY_TEST_CHILD").is_some() {
            let (events, receiver) = mpsc::channel();
            events.send(true)?;
            guard(receiver, false)?;
            println!("ready");
            std::io::stdout().flush()?;
            std::io::stdin().read_line(&mut String::new())?;
            events.send(false)?;
            std::thread::sleep(Duration::from_secs(2));
            anyhow::bail!("session survived the lock")
        }
        let mut samples = Vec::new();
        for _ in 0..100 {
            let mut child = Command::new(std::env::current_exe()?)
                .args(["session_exit_latency", "--ignored", "--nocapture"])
                .env("HISTORY_TEST_CHILD", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let output = child
                .stdout
                .take()
                .ok_or_else(|| anyhow::anyhow!("no output"))?;
            let mut lines = std::io::BufReader::new(output).lines();
            ensure!(
                lines.any(|line| line.as_deref().is_ok_and(|s| s.ends_with("ready"))),
                "no startup"
            );
            let start = Instant::now();
            child
                .stdin
                .take()
                .ok_or_else(|| anyhow::anyhow!("no input"))?
                .write_all(b"lock\n")?;
            ensure!(child.wait()?.success(), "lock failure");
            samples.push(start.elapsed());
        }
        samples.sort();
        eprintln!("lock to exit p50 {:?} p99 {:?}", samples[49], samples[98]);
        assert!(samples[98] < Duration::from_millis(200));
        Ok(())
    }
}
