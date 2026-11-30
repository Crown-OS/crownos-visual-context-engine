//! What kind of page a browser shows, from the rule table in `data/page_kinds.ron`. The rules
//! are data, so a new site needs no new code.

use std::sync::LazyLock;

use context_protocol::{OpenGraphType, PageKind, PageSignals};
use regex::Regex;
use serde::Deserialize;
use url::Url;

const RULES: &str = include_str!("../data/page_kinds.ron");

static TABLE: LazyLock<Vec<Rule>> = LazyLock::new(|| parse_rules(RULES).unwrap_or_default());

/// The kind of the page with this URL, title and signals. Without a URL or signals, as for a
/// browser without the extension, the title rules still apply.
pub fn classify_page(url: Option<&str>, title: &str, signals: &PageSignals) -> PageKind {
    let url = url.and_then(|url| Url::parse(url).ok());
    let page = Page {
        host: url
            .as_ref()
            .and_then(Url::host_str)
            .map(str::to_ascii_lowercase),
        path: url.as_ref().map(Url::path),
        title,
        signals,
    };
    TABLE
        .iter()
        .find(|rule| rule.matches(&page))
        .map_or(PageKind::Other, |rule| rule.kind)
}

#[derive(Debug, thiserror::Error)]
enum RuleError {
    #[error("page_kinds.ron does not parse: {0}")]
    Ron(#[from] ron::error::SpannedError),
    #[error("a page kind rule has a bad regex: {0}")]
    Regex(#[from] regex::Error),
    #[error("page kind rule {0} has no condition")]
    NoCondition(usize),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleText {
    kind: PageKind,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    og_type: Option<OpenGraphType>,
    #[serde(default)]
    password_field: Option<bool>,
    #[serde(default)]
    video_playing: Option<bool>,
}

#[derive(Debug)]
struct Rule {
    kind: PageKind,
    host: Option<Regex>,
    path: Option<Regex>,
    title: Option<Regex>,
    og_type: Option<OpenGraphType>,
    password_field: Option<bool>,
    video_playing: Option<bool>,
}

struct Page<'a> {
    host: Option<String>,
    path: Option<&'a str>,
    title: &'a str,
    signals: &'a PageSignals,
}

fn parse_rules(text: &str) -> Result<Vec<Rule>, RuleError> {
    let rules: Vec<RuleText> = ron::from_str(text)?;
    rules
        .into_iter()
        .enumerate()
        .map(|(index, rule)| Rule::compile(index, rule))
        .collect()
}

impl Rule {
    fn compile(index: usize, text: RuleText) -> Result<Self, RuleError> {
        let regex = |pattern: Option<String>| pattern.as_deref().map(Regex::new).transpose();
        let rule = Self {
            kind: text.kind,
            host: regex(text.host)?,
            path: regex(text.path)?,
            title: regex(text.title)?,
            og_type: text.og_type,
            password_field: text.password_field,
            video_playing: text.video_playing,
        };
        let has_condition = rule.host.is_some()
            || rule.path.is_some()
            || rule.title.is_some()
            || rule.og_type.is_some()
            || rule.password_field.is_some()
            || rule.video_playing.is_some();
        if has_condition {
            Ok(rule)
        } else {
            Err(RuleError::NoCondition(index))
        }
    }

    fn matches(&self, page: &Page<'_>) -> bool {
        let text_matches = |regex: &Option<Regex>, text: Option<&str>| {
            regex
                .as_ref()
                .is_none_or(|regex| text.is_some_and(|text| regex.is_match(text)))
        };
        let signal_matches =
            |wanted: Option<bool>, seen: bool| wanted.is_none_or(|wanted| wanted == seen);
        text_matches(&self.host, page.host.as_deref())
            && text_matches(&self.path, page.path)
            && text_matches(&self.title, Some(page.title))
            && self
                .og_type
                .is_none_or(|og_type| og_type == page.signals.og_type)
            && signal_matches(self.password_field, page.signals.password_field)
            && signal_matches(self.video_playing, page.signals.video_playing)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const NO_SIGNALS: PageSignals = PageSignals {
        og_type: OpenGraphType::None,
        password_field: false,
        video_playing: false,
    };

    fn of_url(url: &str) -> PageKind {
        classify_page(Some(url), "", &NO_SIGNALS)
    }

    fn of_title(title: &str) -> PageKind {
        classify_page(None, title, &NO_SIGNALS)
    }

    #[test]
    fn the_shipped_table_parses() {
        assert!(parse_rules(RULES).unwrap().len() > 40);
    }

    #[test]
    fn a_rule_without_a_condition_or_with_a_bad_regex_is_refused() {
        assert!(matches!(
            parse_rules("[(kind: Docs)]"),
            Err(RuleError::NoCondition(0))
        ));
        assert!(matches!(
            parse_rules("#![enable(implicit_some)]\n[(kind: Docs, host: \"(\")]"),
            Err(RuleError::Regex(_))
        ));
        assert!(matches!(
            parse_rules("[(kind: Docs, colour: \"red\")]"),
            Err(RuleError::Ron(_))
        ));
    }

    #[test]
    fn pull_requests() {
        assert_eq!(
            of_url("https://github.com/crown-os/crownpositor/pull/12"),
            PageKind::PullRequest
        );
        assert_eq!(
            of_url("https://gitlab.com/group/project/-/merge_requests/7"),
            PageKind::PullRequest
        );
        assert_eq!(
            of_title(
                "Fix flicker by marvel · Pull Request #12 · crown-os/crownpositor — Mozilla Firefox"
            ),
            PageKind::PullRequest
        );
        assert_eq!(
            of_title("Fix flicker (!7) · Merge requests · group / project · GitLab - Brave"),
            PageKind::PullRequest
        );
    }

    #[test]
    fn issues() {
        assert_eq!(
            of_url("https://github.com/crown-os/crownpositor/issues/3"),
            PageKind::Issue
        );
        assert_eq!(
            of_url("https://gitlab.com/group/project/-/issues/3"),
            PageKind::Issue
        );
        assert_eq!(
            of_title("Dock hides · Issue #3 · crown-os/crowndock - Chromium"),
            PageKind::Issue
        );
    }

    #[test]
    fn ci_runs() {
        assert_eq!(
            of_url("https://github.com/crown-os/crownpositor/actions/runs/123456"),
            PageKind::CiRun
        );
        assert_eq!(
            of_url("https://gitlab.com/group/project/-/pipelines/99"),
            PageKind::CiRun
        );
    }

    #[test]
    fn api_key_pages() {
        for url in [
            "https://platform.openai.com/api-keys",
            "https://console.anthropic.com/settings/keys",
            "https://build.nvidia.com/settings/api-keys",
            "https://org.ngc.nvidia.com/setup/api-keys",
            "https://github.com/settings/tokens",
        ] {
            assert_eq!(of_url(url), PageKind::ApiKeys, "{url}");
        }
        assert_eq!(
            of_title("API keys - OpenAI API — Mozilla Firefox"),
            PageKind::ApiKeys
        );
    }

    #[test]
    fn login_pages() {
        assert_eq!(of_url("https://github.com/login"), PageKind::Login);
        assert_eq!(
            of_url("https://accounts.google.com/v3/signin/identifier"),
            PageKind::Login
        );
        assert_eq!(
            of_title("Sign in to GitHub · GitHub — Mozilla Firefox"),
            PageKind::Login
        );
        let password = PageSignals {
            password_field: true,
            ..NO_SIGNALS
        };
        assert_eq!(
            classify_page(Some("https://bank.example/"), "Welcome", &password),
            PageKind::Login
        );
    }

    #[test]
    fn docs() {
        for url in [
            "https://docs.rs/smithay/latest/smithay/",
            "https://docs.python.org/3/library/re.html",
            "https://requests.readthedocs.io/en/latest/",
            "https://doc.rust-lang.org/std/vec/struct.Vec.html",
            "https://developer.mozilla.org/en-US/docs/Web/API/Element",
        ] {
            assert_eq!(of_url(url), PageKind::Docs, "{url}");
        }
        assert_eq!(
            of_title("Vec in std::vec - Rust — Mozilla Firefox"),
            PageKind::Docs
        );
        assert_eq!(
            of_url("https://docs.google.com/document/d/1/edit"),
            PageKind::Other
        );
    }

    #[test]
    fn video() {
        assert_eq!(of_url("https://www.youtube.com/watch"), PageKind::Video);
        assert_eq!(
            of_title("Rust in 100 seconds - YouTube - Brave"),
            PageKind::Video
        );
        let playing = PageSignals {
            video_playing: true,
            ..NO_SIGNALS
        };
        assert_eq!(
            classify_page(Some("https://example.org/talk"), "Talk", &playing),
            PageKind::Video
        );
        let video_page = PageSignals {
            og_type: OpenGraphType::Video,
            ..NO_SIGNALS
        };
        assert_eq!(
            classify_page(Some("https://example.org/talk"), "Talk", &video_page),
            PageKind::Video
        );
    }

    #[test]
    fn mail() {
        assert_eq!(of_url("https://mail.google.com/mail/u/0/"), PageKind::Mail);
        assert_eq!(
            of_title("Inbox (3) - someone@example.org - Gmail — Mozilla Firefox"),
            PageKind::Mail
        );
    }

    #[test]
    fn chat() {
        assert_eq!(of_url("https://app.slack.com/client/T1/C2"), PageKind::Chat);
        assert_eq!(of_url("https://discord.com/channels/1/2"), PageKind::Chat);
        assert_eq!(
            of_title("general (Channel) - Acme - Slack - Chromium"),
            PageKind::Chat
        );
    }

    #[test]
    fn other_pages() {
        assert_eq!(of_url("https://example.org/"), PageKind::Other);
        assert_eq!(of_title("Some page — Mozilla Firefox"), PageKind::Other);
        assert_eq!(
            classify_page(None, "", &PageSignals::default()),
            PageKind::Other
        );
        assert_eq!(of_url("not a url"), PageKind::Other);
    }

    #[test]
    fn a_pull_request_with_a_video_stays_a_pull_request() {
        let playing = PageSignals {
            video_playing: true,
            ..NO_SIGNALS
        };
        assert_eq!(
            classify_page(
                Some("https://github.com/crown-os/crownpositor/pull/12"),
                "",
                &playing
            ),
            PageKind::PullRequest
        );
    }
}
