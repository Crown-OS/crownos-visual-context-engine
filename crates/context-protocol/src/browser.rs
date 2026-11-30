//! What the CrownOS browser extension tells the engine about the focused tab, through the
//! `crown-context-browser` native messaging host. The types hold no free page text and no field
//! value: a field is only a kind, and a page signal is only a flag or a small enum.

use serde::{Deserialize, Serialize};

/// One report about the tab that the user sees in a browser window.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrowserReport {
    /// Scheme, host and path only: no query, fragment or credentials. `None` for an incognito
    /// tab or a page without a URL that may leave the browser.
    pub url: Option<String>,
    /// The tab title. It is untrusted: the page sets it.
    pub title: String,
    /// An incognito or private tab. Its report has no URL and no title.
    pub incognito: bool,
    /// The kind of the form field that has focus.
    pub field: FieldKind,
    pub page_signals: PageSignals,
    /// Whether the browser window of the tab has focus.
    pub window_focused: bool,
}

impl BrowserReport {
    pub const MAX_URL_BYTES: usize = 2_048;
    pub const MAX_TITLE_BYTES: usize = 512;

    /// The report of an incognito tab: the flag and nothing more.
    pub fn incognito() -> Self {
        Self {
            incognito: true,
            ..Self::default()
        }
    }

    /// Whether the URL and the title are in their limits, and an incognito report carries
    /// neither.
    pub fn is_within_limits(&self) -> bool {
        let url_bytes = self.url.as_deref().map_or(0, str::len);
        let fits = url_bytes <= Self::MAX_URL_BYTES && self.title.len() <= Self::MAX_TITLE_BYTES;
        fits && (!self.incognito || (self.url.is_none() && self.title.is_empty()))
    }
}

/// The kind of the focused form field. The value, the name and the placeholder never leave the
/// browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    None,
    Password,
    /// `autocomplete="one-time-code"`, or a short numeric field.
    OneTimeCode,
    Email,
    Url,
    Search,
    Text,
    Textarea,
    Contenteditable,
}

impl FieldKind {
    /// A field whose content is a secret.
    pub const fn is_secret(self) -> bool {
        matches!(self, Self::Password | Self::OneTimeCode)
    }
}

/// What a content script sees about a page without reading its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PageSignals {
    /// The `og:type` meta tag, as its category only.
    pub og_type: OpenGraphType,
    /// The page has an `<input type=password>`.
    pub password_field: bool,
    /// A `<video>` of the page plays.
    pub video_playing: bool,
}

/// The category of the `og:type` meta tag: the part before the first dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenGraphType {
    /// The page has no `og:type`.
    #[default]
    None,
    Website,
    Article,
    Video,
    Music,
    Profile,
    Book,
    #[serde(other)]
    Other,
}

/// What a browser page is, for the screen states that make suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PageKind {
    PullRequest,
    Issue,
    CiRun,
    ApiKeys,
    Login,
    Docs,
    Video,
    Mail,
    Chat,
    #[default]
    Other,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_report_survives_postcard() {
        let report = BrowserReport {
            url: Some("https://github.com/crown-os/crownpositor/pull/12".to_owned()),
            title: "Fix flicker · Pull Request #12 · crown-os/crownpositor".to_owned(),
            incognito: false,
            field: FieldKind::OneTimeCode,
            page_signals: PageSignals {
                og_type: OpenGraphType::Website,
                password_field: true,
                video_playing: false,
            },
            window_focused: true,
        };
        let bytes = postcard::to_stdvec(&report).unwrap();
        assert_eq!(
            postcard::from_bytes::<BrowserReport>(&bytes).unwrap(),
            report
        );
    }

    #[test]
    fn limits_hold_for_the_url_the_title_and_incognito() {
        let mut report = BrowserReport {
            title: "a".repeat(BrowserReport::MAX_TITLE_BYTES),
            ..BrowserReport::default()
        };
        assert!(report.is_within_limits());
        report.title.push('a');
        assert!(!report.is_within_limits());
        assert!(BrowserReport::incognito().is_within_limits());
        let leaky = BrowserReport {
            title: "secret plans".to_owned(),
            ..BrowserReport::incognito()
        };
        assert!(!leaky.is_within_limits());
    }

    #[test]
    fn only_secret_fields_are_secret() {
        assert!(FieldKind::Password.is_secret());
        assert!(FieldKind::OneTimeCode.is_secret());
        assert!(!FieldKind::Email.is_secret());
        assert!(!FieldKind::None.is_secret());
    }
}
