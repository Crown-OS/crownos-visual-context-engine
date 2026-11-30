//! Things that must never become a memory even when they are on screen.

mod cleaning;
mod documents;
mod names;
mod redaction;

use std::sync::LazyLock;

use regex::Regex;

use crate::util::luhn;

pub use cleaning::clean_secret_lines;
pub use documents::is_secret_document;
pub use names::secret_names;
pub use redaction::{SECRET_PLACEHOLDER, redact_secrets};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    AwsAccessKey,
    PrivateKey,
    Jwt,
    ApiToken,
    PaymentCard,
    Iban,
}

/// Where a secret value is in the text. For a rule that matches a name and a
/// value, such as `OPENAI_API_KEY=sk-…`, the span covers the value only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretMatch {
    pub kind: SecretKind,
    pub start: usize,
    pub end: usize,
}

/// The words that make a name a secret name when they are a whole segment of
/// it: `OPENAI_API_KEY`, `db.password` and `apiKey` are secret names,
/// `KEYBOARD` and `PASSPORT` are not.
const SECRET_NAME: &str = r"(?:[A-Za-z0-9]+[_.\-])*(?:api[_\-]?key|key|token|secret|password|passwd|pass|pwd|credentials?)(?:[_.\-][A-Za-z0-9]+)*";

/// A value never holds white space, quotes, `#` or `<`, so the `<secret>`
/// placeholder of [`secret_names`] is not a value.
const VALUE: &str = r##"[^\s'"#<]"##;

struct Detector {
    kind: SecretKind,
    pattern: Regex,
    verify: fn(&str) -> bool,
}

const fn always(_: &str) -> bool {
    true
}

fn luhn_digits(text: &str) -> bool {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (13..=19).contains(&digits.len()) && luhn::is_valid(&digits)
}

fn iban(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    luhn::iban_is_valid(&compact)
}

/// Compiles a pattern that is a constant of this module. A pattern that does
/// not compile matches nothing, and the tests of this module catch it.
fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|_| Regex::new("$^").unwrap_or_else(|_| unreachable!()))
}

static DETECTORS: LazyLock<Vec<Detector>> = LazyLock::new(|| {
    let detector = |kind, pattern: &str, verify| Detector {
        kind,
        pattern: compile(pattern),
        verify,
    };
    let token = |pattern: &str| detector(SecretKind::ApiToken, pattern, always);
    vec![
        detector(
            SecretKind::AwsAccessKey,
            r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
            always,
        ),
        detector(
            SecretKind::PrivateKey,
            r"-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY-----",
            always,
        ),
        detector(
            SecretKind::Jwt,
            r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b",
            always,
        ),
        token(&format!(
            r#"(?im)(?:^|[^A-Za-z0-9_])(?:export[ \t]+)?['"]?{SECRET_NAME}['"]?[ \t]*[:=][ \t]*['"]?(?P<value>{VALUE}{{8,}})"#
        )),
        token(r"(?i)\bbearer[ \t]+(?P<value>[A-Za-z0-9_\-.~+/=]{16,})"),
        token(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36}\b"),
        token(r"\bgithub_pat_[A-Za-z0-9_]{50,}"),
        token(r"\bsk-[A-Za-z0-9_\-]{20,}"),
        token(r"\bnvapi-[A-Za-z0-9_\-]{20,}"),
        token(r"\bhf_[A-Za-z0-9]{30,}"),
        token(r"\bxox[abposr]-[A-Za-z0-9\-]{10,}"),
        token(r"\bAIza[0-9A-Za-z_\-]{35}"),
        token(r"\bglpat-[A-Za-z0-9_\-]{20,}"),
        token(r"\b(?:sk|rk)_live_[A-Za-z0-9]{20,}"),
        token(
            r"(?i)\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|rediss?|amqps?)://[^\s:/@]+:(?P<value>[^\s@/<]+)@",
        ),
        detector(
            SecretKind::PaymentCard,
            r"\b(?:\d[ -]?){13,19}\b",
            luhn_digits,
        ),
        detector(
            SecretKind::Iban,
            r"\b[A-Z]{2}\d{2}(?:[ ]?[A-Z0-9]{4}){2,7}(?:[ ]?[A-Z0-9]{1,4})?\b",
            iban,
        ),
    ]
});

/// Every secret in `text`, in order of appearance. Two rules that match the same span give one
/// match, of the rule that comes first.
pub fn find_secrets(text: &str) -> Vec<SecretMatch> {
    let mut found: Vec<SecretMatch> = DETECTORS
        .iter()
        .flat_map(|detector| {
            detector.pattern.captures_iter(text).filter_map(|captures| {
                let hit = captures.name("value").or_else(|| captures.get(0))?;
                (detector.verify)(hit.as_str()).then_some(SecretMatch {
                    kind: detector.kind,
                    start: hit.start(),
                    end: hit.end(),
                })
            })
        })
        .collect();
    found.sort_by_key(|hit| (hit.start, hit.end));
    found.dedup_by(|later, first| (later.start, later.end) == (first.start, first.end));
    found
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<SecretKind> {
        find_secrets(text).into_iter().map(|hit| hit.kind).collect()
    }

    #[test]
    fn keys_tokens_and_cards_are_found() {
        assert_eq!(
            kinds("export AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE"),
            vec![SecretKind::AwsAccessKey]
        );
        assert_eq!(
            kinds("-----BEGIN RSA PRIVATE KEY-----"),
            vec![SecretKind::PrivateKey]
        );
        assert_eq!(
            kinds(
                "Authorization: eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r_wW1gFWFOEjXk"
            ),
            vec![SecretKind::Jwt]
        );
        assert_eq!(
            kinds("api_key = 'a1b2c3d4e5f6g7h8i9j0k1l2'"),
            vec![SecretKind::ApiToken]
        );
        assert_eq!(
            kinds("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij"),
            vec![SecretKind::ApiToken]
        );
        assert_eq!(
            kinds("card 4111 1111 1111 1111 exp 12/29"),
            vec![SecretKind::PaymentCard]
        );
        assert_eq!(
            kinds("IBAN GB82 WEST 1234 5698 7654 32"),
            vec![SecretKind::Iban]
        );
    }

    #[test]
    fn ordinary_numbers_and_words_pass() {
        assert!(find_secrets("order 4111111111111112 shipped").is_empty());
        assert!(find_secrets("the token of appreciation was small").is_empty());
        assert!(find_secrets("commit 3f9a8c1 fixes #1234, see line 42").is_empty());
        assert!(find_secrets("phone +1 555 0100 2000").is_empty());
    }

    #[test]
    fn matches_come_back_in_text_order() {
        let text = "AKIAIOSFODNN7EXAMPLE then 4111111111111111";
        let found = find_secrets(text);
        assert_eq!(found.len(), 2);
        assert!(found[0].start < found[1].start);
        assert_eq!(&text[found[1].start..found[1].end], "4111111111111111");
    }

    #[test]
    fn provider_keys_in_env_lines_are_found() {
        for line in [
            "NVIDIA_NIM_API_KEY=nvapi-AbCdEfGhIjKlMnOpQrStUvWxYz012345",
            "OPENAI_API_KEY=sk-proj-AbCdEfGhIjKlMnOp_QrStUvWx-Yz0123456789",
            "ANTHROPIC_API_KEY=sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz",
            "export DB_PASSWORD='correct-horse-battery'",
            "HF_TOKEN=hf_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
            r#"{"apiKey": "AbCdEfGhIjKlMnOpQrSt"}"#,
            "Authorization: Bearer AbCdEfGhIjKlMnOpQrStUvWx",
        ] {
            assert!(!find_secrets(line).is_empty(), "{line}");
        }
    }

    #[test]
    fn the_span_of_a_named_value_covers_the_value_only() {
        let line = "NVIDIA_NIM_API_KEY=abcdefgh12345678";
        let found = find_secrets(line);
        assert_eq!(found.len(), 1);
        assert_eq!(&line[found[0].start..found[0].end], "abcdefgh12345678");
    }

    #[test]
    fn names_that_only_contain_a_secret_word_pass() {
        assert!(find_secrets("KEYBOARD_LAYOUT=us-international").is_empty());
        assert!(find_secrets("PASSPORT_COUNTRY=netherlands").is_empty());
        assert!(find_secrets("OPENAI_API_KEY=").is_empty());
        assert!(find_secrets("OPENAI_API_KEY=<secret>").is_empty());
    }
}
