//! The names in text that showed a secret, without any value.

use std::sync::LazyLock;

use regex::Regex;

use super::compile;

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r#"^[ \t]*(?:export[ \t]+)?['"]?(?P<name>[A-Za-z_][A-Za-z0-9_.\-]*)['"]?[ \t]*[:=][ \t]*(?P<value>.*?)[ \t]*$"#,
    )
});

/// What may stay of text that showed a secret: the name of each assignment
/// line, as `NAME=<secret>` when it has a value and `NAME=` when it has none.
/// Every value goes, not only the ones a detector matched, because a value
/// such as `postgres://user:pass@host` holds a secret no detector names.
/// Lines that are not assignments go too.
pub fn secret_names<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    lines
        .into_iter()
        .filter_map(|line| {
            let captures = ASSIGNMENT.captures(line)?;
            let name = captures.name("name")?.as_str();
            let value = captures
                .name("value")
                .map_or("", |value| value.as_str().trim_matches(['\'', '"']));
            Some(if value.is_empty() {
                format!("{name}=")
            } else {
                format!("{name}=<secret>")
            })
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_names_stay() {
        let lines = [
            "# provider keys",
            "NVIDIA_NIM_API_KEY=nvapi-AbCdEfGhIjKlMnOpQrStUvWxYz012345",
            "export OPENAI_API_KEY=\"sk-proj-AbCdEfGhIjKlMnOp\"",
            "ANTHROPIC_API_KEY=",
            "DATABASE_URL=postgres://user:hunter2@db/app",
            "api_key: AbCdEfGhIjKlMnOpQrSt",
            "some prose next to the file",
        ];
        assert_eq!(
            secret_names(lines),
            vec![
                "NVIDIA_NIM_API_KEY=<secret>",
                "OPENAI_API_KEY=<secret>",
                "ANTHROPIC_API_KEY=",
                "DATABASE_URL=<secret>",
                "api_key=<secret>",
            ]
        );
    }

    #[test]
    fn what_stays_holds_no_secret() {
        let names = secret_names(["OPENAI_API_KEY=sk-proj-AbCdEfGhIjKlMnOpQrStUvWx"]);
        assert!(
            names
                .iter()
                .all(|line| super::super::find_secrets(line).is_empty())
        );
    }
}
