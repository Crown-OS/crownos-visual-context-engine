//! Reports of the CrownOS browser extension, from `crown-context-browser`, for the browser window
//! that has focus. The URL goes the same way as an accessibility `DocURL`: a `Text` observation
//! with no lines, through the policy, the secret scan and the engine. An incognito tab, a secret
//! field and an API-key page make the window sensitive.

use std::sync::mpsc::SyncSender;
use std::time::Duration;

use context_core::{Observation, ObservationKind, TextSource, Timestamp, WindowIdent};
use context_engine::{classify_page, is_browser};
use context_protocol::{BrowserReport, PageKind};
use crownos_config::schema::{AppKey, ContextDecision};
use crownos_ipc::RemoteError;

use crate::access::{Grants, is_browser_host};
use crate::shared::Shared;

/// An incognito window or an API-key page stays sensitive this long after its last report.
const PRIVATE_HOLD: Duration = Duration::from_secs(10 * 60);
/// A password or one-time-code field holds its window this long after it took focus.
const SECRET_FIELD_HOLD: Duration = Duration::from_secs(60);

/// Whether `key` may send browser reports: it is the host, and the user did not refuse it.
pub(crate) fn may_report(grants: &Grants, key: Option<&AppKey>) -> bool {
    key.is_some_and(is_browser_host) && grants.decide(key) != ContextDecision::Denied
}

#[derive(Debug)]
pub(crate) struct BrowserReports {
    /// `None` when contextd replays a trace and does not observe the desktop.
    observations: Option<SyncSender<Observation>>,
    last_url: Option<(WindowIdent, String)>,
}

impl BrowserReports {
    pub(crate) const fn new(observations: Option<SyncSender<Observation>>) -> Self {
        Self {
            observations,
            last_url: None,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.last_url = None;
    }

    pub(crate) fn take(
        &mut self,
        shared: &mut Shared,
        report: &BrowserReport,
    ) -> Result<(), RemoteError> {
        if !report.is_within_limits() {
            return Err(RemoteError::new(
                RemoteError::LIMIT,
                "the URL or the title is too long, or an incognito report has one",
            ));
        }
        let Some(observation) = self.observe(shared, report) else {
            return Ok(());
        };
        if let Some(observations) = &self.observations
            && observations.try_send(observation).is_err()
        {
            tracing::debug!("the observation queue is full; the browser URL is dropped");
        }
        Ok(())
    }

    /// Marks the window sensitive when the report says so, and gives the URL observation when
    /// the URL is new and contextd observes.
    fn observe(&mut self, shared: &mut Shared, report: &BrowserReport) -> Option<Observation> {
        let window = focused_browser_window(shared)?;
        if report.incognito {
            shared.locally_sensitive.mark(&window, PRIVATE_HOLD);
            self.last_url = None;
            return None;
        }
        if !report.window_focused {
            return None;
        }
        let kind = classify_page(report.url.as_deref(), &report.title, &report.page_signals);
        tracing::debug!(?kind, field = ?report.field, "browser report");
        if kind == PageKind::ApiKeys {
            shared.locally_sensitive.mark(&window, PRIVATE_HOLD);
        } else if report.field.is_secret() {
            shared.locally_sensitive.mark(&window, SECRET_FIELD_HOLD);
        }
        let url = report
            .url
            .as_deref()
            .filter(|url| !url.contains(['?', '#']))?;
        let observing = shared.enabled && !shared.paused && shared.engine.is_observing();
        let known = self
            .last_url
            .as_ref()
            .is_some_and(|(last_window, last_url)| *last_window == window && last_url == url);
        if !observing || known {
            return None;
        }
        self.last_url = Some((window.clone(), url.to_owned()));
        Some(Observation::new(
            Timestamp::now(),
            ObservationKind::Text {
                window,
                source: TextSource::Accessibility,
                url: Some(url.to_owned()),
                lines: Vec::new(),
            },
        ))
    }
}

fn focused_browser_window(shared: &Shared) -> Option<WindowIdent> {
    let window = shared.engine.working_memory().focus.as_ref()?;
    let record = shared.engine.window(window)?;
    is_browser(&record.app_id).then(|| window.clone())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;

    use context_core::WindowRecord;
    use context_protocol::{FieldKind, PageSignals};
    use crownos_config::schema::{ContextAccess, Expiry, Grant};

    use super::*;

    fn shared_with_focus(app_id: &str) -> Shared {
        let mut shared = Shared::new(true);
        let window = WindowIdent("w".into());
        shared.engine.ingest(&Observation::new(
            Timestamp::now(),
            ObservationKind::WindowOpened(WindowRecord {
                ident: window.clone(),
                app_id: app_id.into(),
                title: "Page — Mozilla Firefox".into(),
                ..WindowRecord::default()
            }),
        ));
        shared.engine.ingest(&Observation::new(
            Timestamp::now(),
            ObservationKind::Focus(Some(window)),
        ));
        shared
    }

    fn report(url: &str) -> BrowserReport {
        BrowserReport {
            url: Some(url.to_owned()),
            title: "Page".to_owned(),
            window_focused: true,
            ..BrowserReport::default()
        }
    }

    fn window() -> WindowIdent {
        WindowIdent("w".into())
    }

    #[test]
    fn a_report_gives_the_url_of_the_focused_browser_window_once() {
        let mut shared = shared_with_focus("org.mozilla.firefox");
        let mut reports = BrowserReports::new(None);
        let observation = reports
            .observe(&mut shared, &report("https://github.com/a/b/pull/1"))
            .unwrap();
        let ObservationKind::Text {
            window: seen,
            url,
            lines,
            ..
        } = observation.kind
        else {
            panic!("a browser report gives text");
        };
        assert_eq!(seen, window());
        assert_eq!(url.as_deref(), Some("https://github.com/a/b/pull/1"));
        assert!(lines.is_empty());
        assert!(
            reports
                .observe(&mut shared, &report("https://github.com/a/b/pull/1"))
                .is_none()
        );
        assert!(!shared.locally_sensitive.is_marked(&window()));
    }

    #[test]
    fn an_incognito_report_makes_the_window_sensitive_and_stores_nothing() {
        let mut shared = shared_with_focus("brave-browser");
        let mut reports = BrowserReports::new(None);
        assert!(
            reports
                .observe(&mut shared, &BrowserReport::incognito())
                .is_none()
        );
        assert!(shared.locally_sensitive.is_marked(&window()));
    }

    #[test]
    fn secret_fields_and_api_key_pages_make_the_window_sensitive() {
        let mut shared = shared_with_focus("chromium");
        let mut reports = BrowserReports::new(None);
        let password = BrowserReport {
            field: FieldKind::Password,
            ..report("https://github.com/login")
        };
        reports.observe(&mut shared, &password);
        assert!(shared.locally_sensitive.is_marked(&window()));

        let mut shared = shared_with_focus("chromium");
        reports.observe(&mut shared, &report("https://platform.openai.com/api-keys"));
        assert!(shared.locally_sensitive.is_marked(&window()));
    }

    #[test]
    fn reports_for_other_apps_unfocused_windows_or_with_a_query_add_nothing() {
        let mut reports = BrowserReports::new(None);
        let mut editor = shared_with_focus("org.gnome.TextEditor");
        assert!(
            reports
                .observe(&mut editor, &BrowserReport::incognito())
                .is_none()
        );
        assert!(!editor.locally_sensitive.is_marked(&window()));

        let mut shared = shared_with_focus("firefox");
        let unfocused = BrowserReport {
            window_focused: false,
            ..report("https://example.org/")
        };
        assert!(reports.observe(&mut shared, &unfocused).is_none());
        assert!(
            reports
                .observe(&mut shared, &report("https://example.org/a?token=x"))
                .is_none()
        );
        shared.paused = true;
        assert!(
            reports
                .observe(&mut shared, &report("https://example.org/b"))
                .is_none()
        );
    }

    #[test]
    fn reports_over_their_limits_are_refused() {
        let mut shared = shared_with_focus("firefox");
        let mut reports = BrowserReports::new(None);
        let leaky = BrowserReport {
            title: "Bank".to_owned(),
            ..BrowserReport::incognito()
        };
        assert!(reports.take(&mut shared, &leaky).is_err());
        let long = report(&format!(
            "https://example.org/{}",
            "a".repeat(BrowserReport::MAX_URL_BYTES)
        ));
        assert!(reports.take(&mut shared, &long).is_err());
        let video = BrowserReport {
            page_signals: PageSignals {
                video_playing: true,
                ..PageSignals::default()
            },
            window_focused: true,
            ..BrowserReport::default()
        };
        assert!(reports.take(&mut shared, &video).is_ok());
    }

    #[test]
    fn only_the_browser_host_may_report_and_a_refusal_holds() {
        let host = AppKey::HostExecutable {
            path: crate::access::BROWSER_HOST_EXECUTABLE.into(),
        };
        let grants = Grants::from_access(ContextAccess::default());
        assert!(may_report(&grants, Some(&host)));
        assert!(!may_report(&grants, None));
        let agent = AppKey::Spawned {
            component: "agent".to_owned(),
        };
        let granted = Grants::from_access(ContextAccess {
            grants: BTreeMap::from([(
                agent.to_string(),
                Grant {
                    scopes: vec![crownos_config::schema::Scope::Engine],
                    expires: Expiry::Never,
                },
            )]),
            ..ContextAccess::default()
        });
        assert!(!may_report(&granted, Some(&agent)));
        let refused = Grants::from_access(ContextAccess {
            denied: vec![host.to_string()],
            ..ContextAccess::default()
        });
        assert!(!may_report(&refused, Some(&host)));
    }
}
