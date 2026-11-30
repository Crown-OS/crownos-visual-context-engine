//! The part of a tab URL that may leave the host: scheme, host and path. Query strings and
//! fragments carry `code=`, `state=` and tokens, and the user part carries passwords.

use url::Url;

/// `data:`, `blob:` and `javascript:` URLs hold page content, so they never pass.
const SCHEMES: &[&str] = &["http", "https", "file", "about", "chrome", "brave"];

/// The URL without its query, fragment and credentials, or `None` when it does not parse or its
/// scheme is not allowed.
pub(crate) fn strip_url(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if !SCHEMES.contains(&url.scheme()) {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_fragments_and_credentials_go() {
        assert_eq!(
            strip_url("https://example.org/callback?code=abc&state=xyz#token=t").as_deref(),
            Some("https://example.org/callback")
        );
        assert_eq!(
            strip_url("https://user:hunter2@example.org/a").as_deref(),
            Some("https://example.org/a")
        );
        assert_eq!(
            strip_url("about:logins?filter=bank").as_deref(),
            Some("about:logins")
        );
    }

    #[test]
    fn urls_that_hold_content_never_pass() {
        assert_eq!(strip_url("data:text/html,<p>secret</p>"), None);
        assert_eq!(strip_url("javascript:alert(1)"), None);
        assert_eq!(strip_url("blob:https://example.org/1234"), None);
        assert_eq!(strip_url("not a url"), None);
    }
}
