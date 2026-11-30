//! The messages of the extension, read with strict types: an unknown field, an unknown field
//! kind or a URL over the limit refuses the whole message. No type has a place for a field
//! value or for page text.

use context_protocol::{BrowserReport, FieldKind, OpenGraphType, PageSignals};
use serde::Deserialize;

use crate::page_url::strip_url;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ExtensionMessage {
    /// The tab that the user sees changed, its page changed, or its window took or lost focus.
    /// An incognito tab sends `{"kind": "tab", "incognito": true}` and nothing more.
    Tab {
        incognito: bool,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        tab_id: Option<u32>,
        #[serde(default)]
        window_focused: Option<bool>,
    },
    /// A form field took or lost focus.
    Field { tab_id: u32, field: FieldKind },
    /// What the content script of the top frame sees on its page.
    Signals {
        tab_id: u32,
        og_type: OpenGraphType,
        password_field: bool,
        video_playing: bool,
    },
}

/// A message after its checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Update {
    Incognito,
    Tab {
        tab_id: u32,
        url: Option<String>,
        title: String,
        window_focused: bool,
    },
    Field {
        tab_id: u32,
        field: FieldKind,
    },
    Signals {
        tab_id: u32,
        signals: PageSignals,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum MessageError {
    #[error("the message does not parse: {0}")]
    Json(#[from] serde_json::Error),
    #[error("a tab message needs tab_id and window_focused")]
    MissingTab,
    #[error("the URL is longer than {} bytes", BrowserReport::MAX_URL_BYTES)]
    UrlTooLong,
}

impl Update {
    pub(crate) fn from_json(frame: &[u8]) -> Result<Self, MessageError> {
        match serde_json::from_slice(frame)? {
            // Any message that says incognito counts as incognito, whatever else it carries.
            ExtensionMessage::Tab {
                incognito: true, ..
            } => Ok(Self::Incognito),
            ExtensionMessage::Tab {
                url,
                title,
                tab_id,
                window_focused,
                ..
            } => {
                let (Some(tab_id), Some(window_focused)) = (tab_id, window_focused) else {
                    return Err(MessageError::MissingTab);
                };
                let url = url.as_deref().and_then(strip_url);
                if url
                    .as_ref()
                    .is_some_and(|url| url.len() > BrowserReport::MAX_URL_BYTES)
                {
                    return Err(MessageError::UrlTooLong);
                }
                Ok(Self::Tab {
                    tab_id,
                    url,
                    title: truncate(title.unwrap_or_default(), BrowserReport::MAX_TITLE_BYTES),
                    window_focused,
                })
            }
            ExtensionMessage::Field { tab_id, field } => Ok(Self::Field { tab_id, field }),
            ExtensionMessage::Signals {
                tab_id,
                og_type,
                password_field,
                video_playing,
            } => Ok(Self::Signals {
                tab_id,
                signals: PageSignals {
                    og_type,
                    password_field,
                    video_playing,
                },
            }),
        }
    }
}

/// `text` cut to at most `limit` bytes, at a character boundary.
fn truncate(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let end = (0..=limit)
            .rev()
            .find(|index| text.is_char_boundary(*index))
            .unwrap_or(0);
        text.truncate(end);
    }
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<Update, MessageError> {
        Update::from_json(json.as_bytes())
    }

    #[test]
    fn a_tab_message_gives_the_url_without_its_query() {
        let update = parse(
            r#"{"kind":"tab","url":"https://github.com/login/oauth?code=abc#x","title":"Sign in to GitHub","incognito":false,"tab_id":7,"window_focused":true}"#,
        )
        .unwrap();
        assert_eq!(
            update,
            Update::Tab {
                tab_id: 7,
                url: Some("https://github.com/login/oauth".to_owned()),
                title: "Sign in to GitHub".to_owned(),
                window_focused: true,
            }
        );
    }

    #[test]
    fn an_incognito_message_keeps_only_the_flag() {
        assert_eq!(
            parse(r#"{"kind":"tab","incognito":true}"#).unwrap(),
            Update::Incognito
        );
        assert_eq!(
            parse(r#"{"kind":"tab","incognito":true,"url":"https://bank.example/","title":"Bank","tab_id":3,"window_focused":true}"#)
                .unwrap(),
            Update::Incognito
        );
    }

    #[test]
    fn unknown_fields_are_refused() {
        for json in [
            r#"{"kind":"tab","incognito":false,"tab_id":1,"window_focused":true,"text":"page text"}"#,
            r#"{"kind":"field","tab_id":1,"field":"password","value":"hunter2"}"#,
            r#"{"kind":"field","tab_id":1,"field":"text","name":"card","placeholder":"Card number"}"#,
            r#"{"kind":"signals","tab_id":1,"og_type":"video","password_field":false,"video_playing":true,"body":"x"}"#,
            r#"{"kind":"selection","text":"secret"}"#,
        ] {
            assert!(
                matches!(parse(json), Err(MessageError::Json(_))),
                "{json} must be refused"
            );
        }
    }

    #[test]
    fn no_field_value_or_page_text_fits_in_the_types() {
        assert!(parse(r#"{"kind":"field","tab_id":1,"field":"hunter2"}"#).is_err());
        assert!(parse(r#"{"kind":"field","tab_id":1,"field":{"password":"hunter2"}}"#).is_err());
        assert!(
            parse(r#"{"kind":"signals","tab_id":1,"og_type":{"text":"x"},"password_field":false,"video_playing":false}"#)
                .is_err()
        );
        let Update::Signals { signals, .. } = parse(
            r#"{"kind":"signals","tab_id":1,"og_type":"Call me at 555-0100","password_field":true,"video_playing":false}"#,
        )
        .unwrap() else {
            panic!("signals stay signals");
        };
        assert_eq!(signals.og_type, OpenGraphType::Other);
    }

    #[test]
    fn every_field_kind_parses() {
        for (name, kind) in [
            ("password", FieldKind::Password),
            ("one_time_code", FieldKind::OneTimeCode),
            ("email", FieldKind::Email),
            ("url", FieldKind::Url),
            ("search", FieldKind::Search),
            ("text", FieldKind::Text),
            ("textarea", FieldKind::Textarea),
            ("contenteditable", FieldKind::Contenteditable),
            ("none", FieldKind::None),
        ] {
            let json = format!(r#"{{"kind":"field","tab_id":2,"field":"{name}"}}"#);
            assert_eq!(
                parse(&json).unwrap(),
                Update::Field {
                    tab_id: 2,
                    field: kind
                }
            );
        }
    }

    #[test]
    fn long_urls_are_refused_and_long_titles_are_cut() {
        let long_url = format!(
            "https://example.org/{}",
            "a".repeat(BrowserReport::MAX_URL_BYTES)
        );
        let json = format!(
            r#"{{"kind":"tab","url":"{long_url}","incognito":false,"tab_id":1,"window_focused":true}}"#
        );
        assert!(matches!(parse(&json), Err(MessageError::UrlTooLong)));

        let long_title = "é".repeat(BrowserReport::MAX_TITLE_BYTES);
        let json = format!(
            r#"{{"kind":"tab","title":"{long_title}","incognito":false,"tab_id":1,"window_focused":true}}"#
        );
        let Update::Tab { title, .. } = parse(&json).unwrap() else {
            panic!("a tab stays a tab");
        };
        assert_eq!(title.len(), BrowserReport::MAX_TITLE_BYTES);
    }

    /// Frames that Chromium sent from a login page with field values, page text and a secret
    /// query string.
    const CHROMIUM_FRAMES: &str = r#"{"kind":"signals","tab_id":1201313454,"og_type":"website","password_field":true,"video_playing":false}
{"kind":"tab","url":"http://127.0.0.1:8765/login.html","title":"Sign in to Example","incognito":false,"tab_id":1201313454,"window_focused":true}
{"kind":"field","tab_id":1201313454,"field":"text"}
{"kind":"field","tab_id":1201313454,"field":"password"}
{"kind":"field","tab_id":1201313454,"field":"one_time_code"}
{"kind":"tab","url":"http://127.0.0.1:8765/crown-os/crownpositor/pull/12","title":"Fix flicker · Pull Request #12 · crown-os/crownpositor","incognito":false,"tab_id":1201313454,"window_focused":true}"#;

    #[test]
    fn frames_recorded_from_chromium_parse() {
        for line in CHROMIUM_FRAMES.lines() {
            assert!(parse(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn a_tab_message_without_its_tab_is_refused() {
        assert!(matches!(
            parse(r#"{"kind":"tab","incognito":false}"#),
            Err(MessageError::MissingTab)
        ));
    }
}
