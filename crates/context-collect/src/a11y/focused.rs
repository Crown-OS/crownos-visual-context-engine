use atspi::AccessibilityConnection;
use std::cell::RefCell;
use std::time::Duration;
use tokio::time::Instant;

use super::{
    AccessibilityBusConnection, FrameContent,
    applications::{ApplicationDirectory, root_of},
    health::ObjectHealth,
    read::{active_frame, read_frame},
};
use crate::{FocusedRead, apps::AppResolver};

/// Read a complete active frame only when its process and title identify one surface.
pub async fn read_focused(
    snapshot: &mut FocusedRead,
    allowed: impl Fn() -> bool,
) -> Option<Vec<String>> {
    if !allowed() || snapshot.window().pid <= 0 || snapshot.window().title.trim().is_empty() {
        return None;
    }
    let connection = AccessibilityConnection::new().await.ok()?;
    let bus = AccessibilityBusConnection::new(connection.connection().clone());
    let health = RefCell::new(ObjectHealth::default());
    let mut apps = ApplicationDirectory::default();
    let application = apps
        .find_for(
            &bus,
            &health,
            &mut AppResolver::default(),
            snapshot.window(),
        )
        .await?;
    let info = apps.describe(&bus, &health, &application).await;
    if info.pid != snapshot.window().pid {
        return None;
    }
    let root = root_of(&application)?;
    let reader = bus.reader(
        info.toolkit,
        &health,
        Instant::now() + Duration::from_millis(200),
    );
    let frame = active_frame(&reader, &root).await.ok()??;
    let title = reader.name(&frame).await.ok()?;
    if !snapshot.still_current()
        || !allowed()
        || title != snapshot.window().title
        || !snapshot.link().with_windows(|windows| {
            windows
                .iter()
                .filter(|window| window.pid == info.pid && window.title == title)
                .count()
                == 1
        })
    {
        return None;
    }
    let FrameContent::Text {
        lines,
        complete: true,
        url: None,
        ..
    } = read_frame(&reader, &root, &frame).await.ok()?
    else {
        return None;
    };
    (allowed() && snapshot.still_current() && !lines.is_empty()).then_some(lines)
}
