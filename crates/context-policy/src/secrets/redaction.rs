//! Text with each secret value replaced and everything else kept.

use std::borrow::Cow;

use super::find_secrets;

pub const SECRET_PLACEHOLDER: &str = "<secret>";

/// `text` with the span of each secret value replaced by [`SECRET_PLACEHOLDER`].
/// The name before `=` and the rest of the text stay. Text with no secret is
/// borrowed, not copied.
pub fn redact_secrets(text: &str) -> Cow<'_, str> {
    let found = find_secrets(text);
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut redacted = String::with_capacity(text.len());
    let mut kept_until = 0;
    for hit in found {
        if hit.start < kept_until {
            kept_until = kept_until.max(hit.end);
            continue;
        }
        redacted.push_str(text.get(kept_until..hit.start).unwrap_or_default());
        redacted.push_str(SECRET_PLACEHOLDER);
        kept_until = hit.end;
    }
    redacted.push_str(text.get(kept_until..).unwrap_or_default());
    Cow::Owned(redacted)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_title_keeps_everything_but_the_value() {
        let title = "curl -H 'Authorization: Bearer abcdefghijklmnop0123456789' - kitty";
        assert_eq!(
            redact_secrets(title),
            "curl -H 'Authorization: Bearer <secret>' - kitty"
        );
    }

    #[test]
    fn two_secrets_in_one_line_are_both_replaced() {
        let line = "AKIAIOSFODNN7EXAMPLE and ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij";
        assert_eq!(redact_secrets(line), "<secret> and <secret>");
    }

    #[test]
    fn text_without_a_secret_is_borrowed() {
        assert!(matches!(
            redact_secrets("main.rs - suja - Visual Studio Code"),
            Cow::Borrowed(_)
        ));
    }
}
