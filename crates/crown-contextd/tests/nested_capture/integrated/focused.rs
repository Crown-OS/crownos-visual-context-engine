use super::*;
use anyhow::Context;
use context_protocol::{
    FocusedReply,
    context::{Client, focused_v1},
};
use crownos_ipc::ServiceBuilder;

fn request(client: &mut Client) -> anyhow::Result<FocusedReply> {
    let mut start = true;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let result = client.call_blocking::<focused_v1>(
            &focused_v1 { start },
            Vec::new(),
            Some(Duration::from_secs(1)),
        )?;
        if result != FocusedReply::Pending {
            return Ok(result);
        }
        start = false;
        std::thread::sleep(Duration::from_millis(4));
    }
    anyhow::bail!("focused read timed out")
}

#[test]
#[ignore = "run in the nested compositor namespace"]
fn focused_terminal_without_history() -> anyhow::Result<()> {
    let compositor_binary = std::env::var_os("VCGE_NESTED_COMPOSITOR").context("compositor")?;
    assert_engine_is_this_build();
    let root = test_root();
    let runtime = private_directory(&root.join("run"));
    let config = private_directory(&root.join("config"));
    write_config(&config);
    let voice = std::env::var_os("SUJA_VOICE_TEST").map(PathBuf::from);
    let mut access = grants(&std::env::current_exe()?, "Metadata, Text", true);
    if let Some(path) = &voice {
        let entry = format!(
            "{:?}: (scopes: [Metadata, Text], expires: Never), ",
            format!("exe:{}", path.canonicalize()?.display())
        );
        access = access.replacen("grants: {", &format!("grants: {{{entry}"), 1);
    }
    fs::write(config.join("context_access.ron"), access)?;
    let (_bus, bus) = private_bus(&runtime);
    let session = Session {
        runtime: runtime.clone(),
        config,
        bus,
    };
    let _compositor = Process::start(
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
    let _registry = start_a11y_registry(&session, &root.join("registry.log"));
    let services = private_directory(&runtime.join("crownos"));
    std::thread::sleep(Duration::from_secs(3));
    let _gtk = Process::start(
        "GTK terminal fixture",
        session.client("python3", &display).args([
            "-c",
            GTK_PROBE,
            "org.kde.konsole",
            GTK_TITLE,
            "$ cargo check",
            "error: could not compile `example`",
            fake_inferd::SECRET_LINE,
            "60000",
        ]),
        &root.join("gtk.log"),
    );
    let state = root.join("history");
    let _daemon = Process::start(
        "on demand",
        session
            .client(ENGINE, &display)
            .arg("--on-demand")
            .arg("--state-dir")
            .arg(&state)
            .arg("--socket-dir")
            .arg(&services),
        &root.join("contextd.log"),
    );
    std::thread::sleep(Duration::from_secs(2));
    let mut client = Client::connect_in(&services)?;
    assert_eq!(request(&mut client)?, FocusedReply::Unavailable);
    let mut vault = ServiceBuilder::new("crownos-secrets")
        .directory(&services)
        .build()?;
    std::thread::spawn(move || {
        let _ = crownos_ipc::blocking::serve(&mut vault, |server, peer, message| {
            // Postcard encodes an empty list of vault matches as a zero byte.
            server
                .reply(peer, message.req_id, &[0], Vec::new())
                .map(|()| true)
        });
    });
    let mut samples = Vec::new();
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(5));
        let start = Instant::now();
        let reply = request(&mut client)?;
        samples.push(start.elapsed());
        let FocusedReply::Accessibility { lines } = reply else {
            anyhow::bail!("missing text in {root:?}")
        };
        assert!(lines.iter().any(|line| line.contains("could not compile")));
        assert!(lines.iter().any(|line| line.contains("$ cargo check")));
    }
    samples.sort_unstable();
    eprintln!("focused read p50 {:?} p95 {:?}", samples[15], samples[28]);
    if let Some(path) = voice {
        let output = session
            .client(path, &display)
            .args(["spoken_terminal_roundtrip", "--ignored", "--nocapture"])
            .output()?;
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        anyhow::ensure!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "voice test did not pass"
        );
    }
    assert!(!state.exists());
    Ok(())
}
