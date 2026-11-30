//! The state of the tab that the user sees, built from the extension's updates. A field or a
//! signal of another tab is ignored, and a new page starts with no field and no signals.

use context_protocol::{BrowserReport, FieldKind, PageSignals};

use crate::message::Update;

#[derive(Debug, Default)]
pub(crate) struct TabState {
    tab_id: Option<u32>,
    report: BrowserReport,
    sent: Option<BrowserReport>,
}

impl TabState {
    /// Applies `update`, and gives the report to send when it changed what contextd knows.
    pub(crate) fn apply(&mut self, update: Update) -> Option<BrowserReport> {
        match update {
            Update::Incognito => {
                self.tab_id = None;
                self.report = BrowserReport::incognito();
            }
            Update::Tab {
                tab_id,
                url,
                title,
                window_focused,
            } => {
                if self.tab_id != Some(tab_id) || self.report.url != url {
                    self.report.field = FieldKind::None;
                    self.report.page_signals = PageSignals::default();
                }
                self.tab_id = Some(tab_id);
                self.report.url = url;
                self.report.title = title;
                self.report.incognito = false;
                self.report.window_focused = window_focused;
            }
            Update::Field { tab_id, field } if self.tab_id == Some(tab_id) => {
                self.report.field = field;
            }
            Update::Signals { tab_id, signals } if self.tab_id == Some(tab_id) => {
                self.report.page_signals = signals;
            }
            Update::Field { .. } | Update::Signals { .. } => return None,
        }
        if self.sent.as_ref() == Some(&self.report) {
            return None;
        }
        self.sent = Some(self.report.clone());
        self.sent.clone()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use context_protocol::OpenGraphType;

    use super::*;

    fn tab(tab_id: u32, url: &str) -> Update {
        Update::Tab {
            tab_id,
            url: Some(url.to_owned()),
            title: "Page".to_owned(),
            window_focused: true,
        }
    }

    #[test]
    fn fields_and_signals_of_the_seen_tab_are_merged_once() {
        let mut state = TabState::default();
        assert!(state.apply(tab(1, "https://github.com/login")).is_some());
        assert!(state.apply(tab(1, "https://github.com/login")).is_none());
        let report = state
            .apply(Update::Field {
                tab_id: 1,
                field: FieldKind::Password,
            })
            .unwrap();
        assert_eq!(report.field, FieldKind::Password);
        assert!(
            state
                .apply(Update::Field {
                    tab_id: 2,
                    field: FieldKind::Text,
                })
                .is_none()
        );
        let signals = PageSignals {
            og_type: OpenGraphType::Website,
            password_field: true,
            video_playing: false,
        };
        let report = state.apply(Update::Signals { tab_id: 1, signals }).unwrap();
        assert_eq!(report.page_signals, signals);
        assert_eq!(report.field, FieldKind::Password);
    }

    #[test]
    fn a_new_page_forgets_the_old_field_and_signals() {
        let mut state = TabState::default();
        state.apply(tab(1, "https://github.com/login"));
        state.apply(Update::Field {
            tab_id: 1,
            field: FieldKind::Password,
        });
        let report = state.apply(tab(1, "https://github.com/")).unwrap();
        assert_eq!(report.field, FieldKind::None);
        assert_eq!(report.page_signals, PageSignals::default());
    }

    #[test]
    fn an_incognito_tab_forgets_everything_and_takes_no_fields() {
        let mut state = TabState::default();
        state.apply(tab(1, "https://example.org/"));
        let report = state.apply(Update::Incognito).unwrap();
        assert_eq!(report, BrowserReport::incognito());
        assert!(
            state
                .apply(Update::Field {
                    tab_id: 1,
                    field: FieldKind::Password,
                })
                .is_none()
        );
    }
}
