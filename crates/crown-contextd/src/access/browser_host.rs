//! The one caller that may send browser reports: the native messaging host of the CrownOS
//! browser extension.
//!
//! The host reads nothing from the Context API, so it has no grant in `context_access.ron` and
//! is not asked about on first use. contextd knows it by its `AppKey`. A key that the user put in
//! `denied` is still refused. As for every host executable, the key records which program
//! connected, and another program of the same user can pretend to be it. A forged report can
//! only add an untrusted URL to the focused browser window or make that window sensitive.

use std::path::Path;

use crownos_config::schema::AppKey;

pub(crate) const BROWSER_HOST_EXECUTABLE: &str = "/usr/bin/crown-context-browser";

pub(crate) fn is_browser_host(key: &AppKey) -> bool {
    matches!(key, AppKey::HostExecutable { path } if path == Path::new(BROWSER_HOST_EXECUTABLE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_host_is_the_browser_host() {
        assert!(is_browser_host(&AppKey::HostExecutable {
            path: BROWSER_HOST_EXECUTABLE.into(),
        }));
        assert!(!is_browser_host(&AppKey::HostExecutable {
            path: "/home/user/target/debug/crown-context-browser".into(),
        }));
        assert!(!is_browser_host(&AppKey::Spawned {
            component: "crown-context-browser".to_owned(),
        }));
    }
}
