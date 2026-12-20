//! Runs crown-contextd on an empty replay with a scratch `context_access.ron`
//! and checks the Context API against it: a caller gets what its grant
//! allows, and removing the grant disconnects it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use context_protocol::context::{Client, current_context, explain, report_browser, status};
use context_protocol::{BrowserReport, MemoryKind, MemoryRef};
use crownos_ipc::{Error, RemoteError};

const TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));
const STARTUP: Duration = Duration::from_secs(30);
/// No portal can be reached, so a first-use question fails at once instead
/// of opening a dialog on the user's screen.
const NO_SESSION_BUS: &str = "unix:path=/nonexistent/bus";
/// No display either: the consent dialog cannot show, so nobody is asked.
const NO_DISPLAY: &str = "/nonexistent/wayland-0";

struct KilledOnDrop(Child);

impl Drop for KilledOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn grants(caller: &Path, scopes: &str) -> String {
    format!(
        "(host_default: Deny, migrated_agents: true, grants: {{\"exe:{}\": (scopes: [{scopes}], expires: Never)}})\n",
        caller.display()
    )
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) -> anyhow::Result<()> {
    let started = Instant::now();
    while started.elapsed() < STARTUP {
        if ready() {
            return Ok(());
        }
        sleep(Duration::from_millis(100));
    }
    bail!("timed out waiting for {what}")
}

#[test]
fn a_caller_gets_its_grant_and_loses_the_connection_with_it() -> anyhow::Result<()> {
    let scratch = PathBuf::from(format!("/tmp/w1b-ctxd-{}-grant", std::process::id()));
    let config = scratch.join("config");
    let state = scratch.join("state");
    let sockets = scratch.join("rt");
    for directory in [&config, &state, &sockets] {
        std::fs::create_dir_all(directory)?;
    }
    let trace = scratch.join("trace.json");
    std::fs::write(&trace, r#"{"seed":0,"observations":[],"gold":[]}"#)?;
    let access = config.join("context_access.ron");
    let this_test = std::env::current_exe()?;
    std::fs::write(&access, grants(&this_test, "Metadata"))?;

    let _daemon = KilledOnDrop(
        Command::new(env!("CARGO_BIN_EXE_crown-contextd"))
            .arg("--replay")
            .arg(&trace)
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&sockets)
            .env("CROWN_CONFIG_DIR", &config)
            .env("XDG_RUNTIME_DIR", &sockets)
            .env("DBUS_SESSION_BUS_ADDRESS", NO_SESSION_BUS)
            .env("WAYLAND_DISPLAY", NO_DISPLAY)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let socket = sockets.join(format!("{}.sock", context_protocol::SERVICE));
    wait_until("the context socket", || socket.exists())?;

    let mut client = Client::connect_in(&sockets)?;
    client.call_blocking::<status>(&status {}, Vec::new(), TIMEOUT)?;
    client.call_blocking::<current_context>(&current_context {}, Vec::new(), TIMEOUT)?;
    let refused = client.call_blocking::<explain>(
        &explain {
            memory: MemoryRef {
                kind: MemoryKind::Segment,
                id: 1,
            },
        },
        Vec::new(),
        TIMEOUT,
    );
    match refused {
        Err(Error::Remote(error)) if error.code == RemoteError::UNAUTHORIZED => {}
        other => bail!("explain without the text scope gave {other:?}"),
    }

    std::fs::write(&access, "(host_default: Deny, migrated_agents: true)\n")?;
    wait_until("the revoked caller to be disconnected", || {
        matches!(
            client.call_blocking::<status>(
                &status {},
                Vec::new(),
                Some(Duration::from_millis(200))
            ),
            Err(Error::Disconnected | Error::Io(_))
        )
    })
    .context("the daemon kept a caller whose grant is gone")?;

    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

#[test]
fn a_caller_without_a_grant_waits_for_the_question_and_gets_a_clear_refusal() -> anyhow::Result<()>
{
    let scratch = PathBuf::from(format!("/tmp/w1b-ctxd-{}-ask", std::process::id()));
    let config = scratch.join("config");
    let state = scratch.join("state");
    let sockets = scratch.join("rt");
    for directory in [&config, &state, &sockets] {
        std::fs::create_dir_all(directory)?;
    }
    let trace = scratch.join("trace.json");
    std::fs::write(&trace, r#"{"seed":0,"observations":[],"gold":[]}"#)?;
    std::fs::write(
        config.join("context_access.ron"),
        "(migrated_agents: true)\n",
    )?;

    let _daemon = KilledOnDrop(
        Command::new(env!("CARGO_BIN_EXE_crown-contextd"))
            .arg("--replay")
            .arg(&trace)
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&sockets)
            .env("CROWN_CONFIG_DIR", &config)
            .env("XDG_RUNTIME_DIR", &sockets)
            .env("DBUS_SESSION_BUS_ADDRESS", NO_SESSION_BUS)
            .env("WAYLAND_DISPLAY", NO_DISPLAY)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let socket = sockets.join(format!("{}.sock", context_protocol::SERVICE));
    wait_until("the context socket", || socket.exists())?;

    let mut client = Client::connect_in(&sockets)?;
    match client.call_blocking::<status>(&status {}, Vec::new(), TIMEOUT) {
        Err(Error::Remote(error))
            if error.code == RemoteError::UNAUTHORIZED
                && error.message.contains("nobody answered") => {}
        other => bail!("a caller without a grant got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

#[test]
fn only_the_browser_host_may_send_browser_reports() -> anyhow::Result<()> {
    let scratch = PathBuf::from(format!("/tmp/w1b-ctxd-{}-browser", std::process::id()));
    let config = scratch.join("config");
    let state = scratch.join("state");
    let sockets = scratch.join("rt");
    for directory in [&config, &state, &sockets] {
        std::fs::create_dir_all(directory)?;
    }
    let trace = scratch.join("trace.json");
    std::fs::write(&trace, r#"{"seed":0,"observations":[],"gold":[]}"#)?;
    let this_test = std::env::current_exe()?;
    std::fs::write(
        config.join("context_access.ron"),
        grants(&this_test, "Metadata, Text, MemoryWrite"),
    )?;

    let _daemon = KilledOnDrop(
        Command::new(env!("CARGO_BIN_EXE_crown-contextd"))
            .arg("--replay")
            .arg(&trace)
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&sockets)
            .env("CROWN_CONFIG_DIR", &config)
            .env("XDG_RUNTIME_DIR", &sockets)
            .env("DBUS_SESSION_BUS_ADDRESS", NO_SESSION_BUS)
            .env("WAYLAND_DISPLAY", NO_DISPLAY)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let socket = sockets.join(format!("{}.sock", context_protocol::SERVICE));
    wait_until("the context socket", || socket.exists())?;

    let mut client = Client::connect_in(&sockets)?;
    let report = report_browser {
        report: BrowserReport::incognito(),
    };
    match client.call_blocking::<report_browser>(&report, Vec::new(), TIMEOUT) {
        Err(Error::Remote(error))
            if error.code == RemoteError::UNAUTHORIZED
                && error.message.contains("crown-context-browser") => {}
        other => bail!("a caller that is not the browser host got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

#[test]
fn disabled_engine_serves_status_without_opening_history() -> anyhow::Result<()> {
    let scratch = std::env::temp_dir().join(format!("context-disabled-{}", std::process::id()));
    std::fs::create_dir(&scratch)?;
    let state = scratch.join("history");
    std::fs::create_dir(&state)?;
    std::fs::write(state.join("key"), "invalid-key-must-never-load")?;
    std::fs::write(scratch.join("visual_context.ron"), "(enabled: false)")?;
    std::fs::write(
        scratch.join("context_access.ron"),
        grants(&std::env::current_exe()?, "Metadata, Text"),
    )?;
    let daemon = KilledOnDrop(
        Command::new(env!("CARGO_BIN_EXE_crown-contextd"))
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&scratch)
            .env("CROWN_CONFIG_DIR", &scratch)
            .env("XDG_RUNTIME_DIR", &scratch)
            .env("DBUS_SESSION_BUS_ADDRESS", NO_SESSION_BUS)
            .env("WAYLAND_DISPLAY", NO_DISPLAY)
            .spawn()?,
    );
    let socket = scratch.join(format!("{}.sock", context_protocol::SERVICE));
    wait_until("disabled context socket", || socket.exists())?;
    let mut client = Client::connect_in(&scratch)?;
    let report = client.call_blocking::<status>(&status {}, Vec::new(), TIMEOUT)?;
    assert!(!report.compositor_connected);
    assert_eq!(report.observations_seen, 0);
    let result = client.call_blocking::<current_context>(&current_context {}, Vec::new(), TIMEOUT);
    assert!(matches!(result, Err(Error::Remote(error)) if error.code == RemoteError::UNAUTHORIZED));
    drop(daemon);
    assert_eq!(
        std::fs::read_to_string(state.join("key"))?,
        "invalid-key-must-never-load"
    );
    assert!(!state.join("context.db").exists());
    std::fs::remove_dir_all(scratch)?;
    Ok(())
}

#[test]
fn on_demand_never_opens_legacy_history() -> anyhow::Result<()> {
    use context_protocol::{FocusedReply, context::focused_v1};
    let scratch = std::env::temp_dir().join(format!("context-ondemand-{}", std::process::id()));
    std::fs::create_dir(&scratch)?;
    let state = scratch.join("history");
    std::fs::write(scratch.join("visual_context.ron"), "(enabled: true)")?;
    std::fs::write(
        scratch.join("context_access.ron"),
        grants(&std::env::current_exe()?, "Metadata, Text"),
    )?;
    let daemon = KilledOnDrop(
        Command::new(env!("CARGO_BIN_EXE_crown-contextd"))
            .arg("--on-demand")
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&scratch)
            .env("CROWN_CONFIG_DIR", &scratch)
            .env("XDG_RUNTIME_DIR", &scratch)
            .env("DBUS_SESSION_BUS_ADDRESS", NO_SESSION_BUS)
            .env("WAYLAND_DISPLAY", NO_DISPLAY)
            .spawn()?,
    );
    let socket = scratch.join(format!("{}.sock", context_protocol::SERVICE));
    wait_until("one-shot socket", || socket.exists())?;
    let mut client = Client::connect_in(&scratch)?;
    let mut stranger = Client::connect_in(&scratch)?;
    let call = |client: &mut Client, start| {
        client.call_blocking::<focused_v1>(&focused_v1 { start }, Vec::new(), TIMEOUT)
    };
    assert_eq!(call(&mut client, true)?, FocusedReply::Pending);
    assert_eq!(call(&mut stranger, false)?, FocusedReply::Unavailable);
    wait_until("request to fail without a display", || {
        matches!(call(&mut client, false), Ok(FocusedReply::Unavailable))
    })?;
    assert_eq!(call(&mut client, false)?, FocusedReply::Unavailable);
    assert!(
        matches!(client.call_blocking::<current_context>(&current_context{},Vec::new(),TIMEOUT),Err(Error::Remote(error)) if error.code == RemoteError::UNAUTHORIZED)
    );
    if std::env::var_os("VCE_BENCH_SOCKET").is_some() {
        let mut times = Vec::new();
        for _ in 0..10000 {
            let start = Instant::now();
            let mut other = Client::connect_in(&scratch)?;
            assert_eq!(call(&mut other, false)?, FocusedReply::Unavailable);
            times.push(start.elapsed());
        }
        times.sort_unstable();
        eprintln!("socket p50 {:?} p99 {:?}", times.get(5000), times.get(9900));
    }
    drop(daemon);
    assert!(!state.exists());
    std::fs::remove_dir_all(scratch)?;
    Ok(())
}
