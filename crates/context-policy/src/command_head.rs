//! The part of a shell command line that may become a memory: the program and, for programs
//! that take one, its subcommand, such as `cargo test` or `git push`. Arguments go, because
//! they hold paths, hosts, messages and tokens.

/// Programs whose first word after the name says what they do.
const TAKES_SUBCOMMAND: [&str; 26] = [
    "apt",
    "brew",
    "bun",
    "cargo",
    "deno",
    "docker",
    "dnf",
    "flatpak",
    "gh",
    "git",
    "go",
    "helm",
    "just",
    "kubectl",
    "make",
    "npm",
    "pacman",
    "paru",
    "pip",
    "pnpm",
    "podman",
    "poetry",
    "rustup",
    "systemctl",
    "uv",
    "yarn",
];
/// Words that run the next word as the command.
const RUNNERS: [&str; 7] = ["builtin", "command", "env", "exec", "nice", "nohup", "time"];
/// Words that run the next word with more rights. They stay in the head, because the
/// assistant must treat such a command with care.
const ELEVATORS: [&str; 3] = ["doas", "pkexec", "sudo"];
const MAX_SUBCOMMAND_LENGTH: usize = 32;

/// The head of `command_line`, or `None` when nothing may be kept: an empty line, or a line
/// that starts with a space, which shells keep out of their history by request.
pub fn command_head(command_line: &str) -> Option<String> {
    if command_line.starts_with([' ', '\t']) {
        return None;
    }
    let mut words = command_line
        .split_whitespace()
        .skip_while(|word| is_assignment(word) || RUNNERS.contains(word));
    let mut head = Vec::with_capacity(3);
    let mut program = program_name(words.next()?);
    if ELEVATORS.contains(&program) {
        head.push(program);
        program = program_name(words.find(|word| !word.starts_with('-'))?);
    }
    head.push(program);
    if TAKES_SUBCOMMAND.contains(&program)
        && let Some(subcommand) = words.next().filter(|word| is_subcommand(word))
    {
        head.push(subcommand);
    }
    Some(head.join(" "))
}

fn program_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn is_subcommand(word: &str) -> bool {
    !word.starts_with('-')
        && word.len() <= MAX_SUBCOMMAND_LENGTH
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | ':'))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn heads_keep_the_program_and_its_subcommand() {
        for (line, head) in [
            ("cargo test -p context-store", "cargo test"),
            ("git commit -s -m 'fix the bug'", "git commit"),
            ("/usr/bin/git push origin main", "git push"),
            ("ls -la ~/secret-plans", "ls"),
            ("RUST_LOG=debug cargo run --release", "cargo run"),
            ("time make check", "make check"),
            ("sudo -E pacman -Syu", "sudo pacman"),
            ("npm run build", "npm run"),
        ] {
            assert_eq!(command_head(line).as_deref(), Some(head), "{line}");
        }
    }

    #[test]
    fn arguments_with_secrets_never_stay() {
        let head = command_head(
            "curl -H 'Authorization: Bearer abcdefghijklmnop0123456789' https://api.example.com",
        )
        .unwrap();
        assert_eq!(head, "curl");
        assert_eq!(
            command_head("OPENAI_API_KEY=sk-proj-AbCdEfGhIjKlMnOpQrSt python3 app.py").as_deref(),
            Some("python3")
        );
        assert_eq!(command_head("git Sk-proj-AbCd").as_deref(), Some("git"));
    }

    #[test]
    fn hidden_and_empty_lines_give_nothing() {
        assert_eq!(command_head(" export TOKEN=abc"), None);
        assert_eq!(command_head(""), None);
        assert_eq!(command_head("FOO=bar"), None);
    }
}
