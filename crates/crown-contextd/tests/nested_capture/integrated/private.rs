use super::*;
use anyhow::Context;
#[test]
#[ignore = "run in the nested compositor namespace"]
fn private_history_disconnect() -> anyhow::Result<()> {
    assert_eq!(std::env::var("VCGE_TEST_DIALOG")?, "fixture");
    let compositor_binary = std::env::var_os("VCGE_NESTED_COMPOSITOR").context("compositor")?;
    assert_engine_is_this_build();
    let root = test_root();
    let runtime = private_directory(&root.join("run"));
    let config = private_directory(&root.join("config"));
    write_config(&config);
    fs::write(
        config.join("context_access.ron"),
        grants(&std::env::current_exe()?, "Metadata, Text", true),
    )?;
    let (_bus, bus) = private_bus(&runtime);
    let session = Session {
        runtime: runtime.clone(),
        config,
        bus,
    };
    let mut compositor = Process::start(
        "crownpositor",
        session
            .command(compositor_binary)
            .env("CROWN_BACKEND", "winit")
            .env("WORKSPACE", "headless")
            .env("CROWN_XWAYLAND_SATELLITE", NO_X11_BRIDGE)
            .env("WAYLAND_DISPLAY", parent_display()),
        &root.join("compositor.log"),
    );
    let display = wait_for_socket(&runtime, Duration::from_secs(30));
    let services = private_directory(&runtime.join("crownos"));
    migration(&session, &display, &services, &root)?;
    let _gtk = Process::start(
        "existing GTK window",
        session.client("python3", &display).args([
            "-c", GTK_PROBE, GTK_APP_ID, GTK_TITLE, GTK_LABEL, GTK_BODY, "fixture", "60000",
        ]),
        &root.join("existing.log"),
    );
    std::thread::sleep(Duration::from_secs(2));
    let state = root.join("history");
    let mut daemon = Process::start(
        "private history",
        session
            .client(ENGINE, &display)
            .arg("--initialize-private-history")
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&services),
        &root.join("contextd.log"),
    );
    let deadline = Instant::now() + Duration::from_secs(12);
    while !fs::read_to_string(root.join("contextd.log"))?.contains("serving the Context API") {
        anyhow::ensure!(
            daemon.child.try_wait()?.is_none() && Instant::now() < deadline,
            "startup failed in {}",
            root.display()
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(!state.join("key").exists());
    let start = Instant::now();
    let store = context_store::Store::unlock_private(&state, "nested-private-fixture")?;
    loop {
        let seen: bool = store.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM apps WHERE app_id = ?1)",
            [GTK_APP_ID],
            |row| row.get(0),
        )?;
        if seen {
            break;
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(5),
            "no existing window in {}",
            root.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(store);
    eprintln!("existing window visible after {:?}", start.elapsed());
    let start = Instant::now();
    compositor.child.kill()?;
    while daemon.child.try_wait()?.is_none() {
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(2),
            "daemon remained alive"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    eprintln!("compositor kill to exit {:?}", start.elapsed());
    assert!(daemon.child.wait()?.success());
    context_store::Store::unlock_private(&state, "nested-private-fixture")?.integrity_check()?;
    Ok(())
}

fn migration(
    session: &Session,
    display: &Path,
    services: &Path,
    root: &Path,
) -> anyhow::Result<()> {
    use context_store::Store;
    let path = private_directory(&root.join("migration"));
    let store = Store::open_dir(&path)?;
    store.connection().execute(
        "INSERT INTO events(kind,t_start,t_end,payload) VALUES('probe',1,2,'fixture')",
        [],
    )?;
    drop(store);
    let key = fs::read(path.join("key"))?;
    let mut interrupted = Process::start(
        "interrupted transfer",
        session
            .client(ENGINE, display)
            .env("FIXTURE_REPLY", "wait")
            .arg("--migrate-private-history")
            .arg("--state-dir")
            .arg(&path)
            .arg("--socket-dir")
            .arg(services),
        &root.join("transfer.log"),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("awaiting-approval").exists() {
        anyhow::ensure!(
            Instant::now() < deadline && interrupted.child.try_wait()?.is_none(),
            "missing retirement dialog"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    interrupted.child.kill()?;
    interrupted.child.wait()?;
    assert_eq!(fs::read(path.join("key"))?, key);
    assert!(Store::open_dir(&path).is_err());
    for reply in ["mismatch", "decline", "approve"] {
        let start = Instant::now();
        let output = session
            .client(ENGINE, display)
            .env("FIXTURE_REPLY", reply)
            .arg("--migrate-private-history")
            .arg("--state-dir")
            .arg(&path)
            .arg("--socket-dir")
            .arg(services)
            .output()?;
        eprintln!("migration {reply} {:?}", start.elapsed());
        for bytes in [&output.stdout, &output.stderr] {
            let log = String::from_utf8_lossy(bytes);
            assert!(
                !log.contains("nested-private-fixture") && !log.contains("serving the Context API")
            );
        }
        if reply == "approve" {
            anyhow::ensure!(
                output.status.success(),
                "approval failed in {}",
                root.display()
            );
            assert!(!path.join("key").exists() && !path.join("context.db").exists());
        } else {
            assert!(!output.status.success());
            assert_eq!(fs::read(path.join("key"))?, key);
            assert!(path.join("context.db").exists());
            assert!(path.join(".migrating-v1").exists());
        }
    }
    assert_eq!(
        Store::unlock_private(&path, "nested-private-fixture")?.count("events")?,
        1
    );
    Ok(())
}
