//! What may stay of text that showed a secret.

use std::sync::LazyLock;

use regex::Regex;

use super::{SECRET_PLACEHOLDER, is_secret_document, redact_secrets, secret_names};

/// The words that make a name a secret name when they are a whole segment of it:
/// `DB_PASSWORD`, `db.password` and `apiKey` are secret names, `KEYBOARD` and `PASSPORT` are
/// not.
const SECRET_NAME: &str = r"(?:[A-Za-z0-9]+[_.\-])*(?:api[_\-]?key|key|token|secret|password|passwd|pass|pwd|credentials?)(?:[_.\-][A-Za-z0-9]+)*";

/// Compiles a pattern that is a constant of this module. A pattern that does not compile
/// matches nothing, and the tests of this module catch it.
fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|_| Regex::new("$^").unwrap_or_else(|_| unreachable!()))
}
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r#"^(?P<head>[ \t]*(?:export[ \t]+)?['"]?(?P<name>[A-Za-z_][A-Za-z0-9_.\-]*)['"]?[ \t]*[:=][ \t]*)(?P<value>.*?)[ \t]*$"#,
    )
});

static IS_SECRET_NAME: LazyLock<Regex> = LazyLock::new(|| compile(&format!("(?i)^{SECRET_NAME}$")));

static PRIVATE_KEY_BEGIN: LazyLock<Regex> =
    LazyLock::new(|| compile(r"-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY-----"));

static PRIVATE_KEY_END: LazyLock<Regex> =
    LazyLock::new(|| compile(r"-----END (?:[A-Z ]+ )?PRIVATE KEY-----"));

/// What may stay of `lines` that showed a secret, in a window with `title`.
///
/// - In a window of a secret file (`.env`, `*.pem`, `id_*` and so on), only the names of the
///   assignments stay, as `NAME=<secret>` or `NAME=`. A value with no known format is still a
///   secret there.
/// - Elsewhere, each line stays with each secret value replaced by `<secret>`. The value of an
///   assignment to a secret name, such as `DB_PASSWORD=hunter2`, goes even when no detector
///   knows its format. A private key block goes from its first line to its last.
pub fn clean_secret_lines(lines: &[String], title: &str) -> Vec<String> {
    if is_secret_document(title) {
        return secret_names(lines.iter().map(String::as_str));
    }
    let mut in_private_key = false;
    let mut kept = Vec::with_capacity(lines.len());
    for line in lines {
        if in_private_key {
            in_private_key = !PRIVATE_KEY_END.is_match(line);
            continue;
        }
        if PRIVATE_KEY_BEGIN.is_match(line) {
            in_private_key = !PRIVATE_KEY_END.is_match(line);
            kept.push(SECRET_PLACEHOLDER.to_owned());
            continue;
        }
        kept.push(without_secret_value(&redact_secrets(line)));
    }
    kept
}

fn without_secret_value(line: &str) -> String {
    let Some(captures) = ASSIGNMENT.captures(line) else {
        return line.to_owned();
    };
    let (Some(head), Some(name), Some(value)) = (
        captures.name("head"),
        captures.name("name"),
        captures.name("value"),
    ) else {
        return line.to_owned();
    };
    let value = value.as_str().trim_matches(['\'', '"']);
    if !IS_SECRET_NAME.is_match(name.as_str()) || value.is_empty() || value == SECRET_PLACEHOLDER {
        return line.to_owned();
    }
    format!("{}{SECRET_PLACEHOLDER}", head.as_str())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn owned(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn a_secret_file_keeps_only_names() {
        let lines = owned(&[
            "# keys",
            "OPENAI_API_KEY=sk-proj-AbCdEfGhIjKlMnOpQrSt",
            "EMPTY_TOKEN=",
        ]);
        assert_eq!(
            clean_secret_lines(&lines, ".env - app - Visual Studio Code"),
            vec!["OPENAI_API_KEY=<secret>", "EMPTY_TOKEN=<empty>"]
        );
    }

    #[test]
    fn other_text_keeps_its_words() {
        let lines = owned(&[
            "Run this to log in:",
            "export GITHUB_TOKEN=ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij",
            "DB_PASSWORD=hunter2",
            "KEYBOARD_LAYOUT=us",
            "then restart the server",
        ]);
        assert_eq!(
            clean_secret_lines(&lines, "README.md - docs - Visual Studio Code"),
            vec![
                "Run this to log in:",
                "export GITHUB_TOKEN=<secret>",
                "DB_PASSWORD=<secret>",
                "KEYBOARD_LAYOUT=us",
                "then restart the server",
            ]
        );
    }

    #[test]
    fn a_private_key_block_goes_whole() {
        let lines = owned(&[
            "the key:",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW",
            "-----END OPENSSH PRIVATE KEY-----",
            "done",
        ]);
        assert_eq!(
            clean_secret_lines(&lines, "notes - Kate"),
            vec!["the key:", "<secret>", "done"]
        );
    }

    #[test]
    fn what_stays_holds_no_secret() {
        let lines = owned(&[
            "curl -H 'Authorization: Bearer abcdefghijklmnop0123456789' https://api.example.com",
            "postgres://admin:s3cr3tpass@db.internal:5432/app",
            concat!("sk_", "live_51HAbCdEfGhIjKlMnOpQrStUv"),
        ]);
        let kept = clean_secret_lines(&lines, "kitty");
        assert!(
            kept.iter()
                .all(|line| super::super::find_secrets(line).is_empty())
        );
        assert!(kept.iter().all(|line| !line.contains("s3cr3tpass")));
    }
}
