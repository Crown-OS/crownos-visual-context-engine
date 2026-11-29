//! Files that hold secrets by their kind, whatever their text looks like.

const SECRET_FILE_NAMES: [&str; 7] = [
    "credentials",
    "credentials.json",
    ".netrc",
    ".npmrc",
    ".pgpass",
    ".pypirc",
    ".git-credentials",
];

const SECRET_EXTENSIONS: [&str; 5] = [".pem", ".key", ".p12", ".pfx", ".env"];

/// What window titles put between a file name, its folder and the app name.
const TITLE_SEPARATORS: [char; 12] = ['/', '\\', '|', '—', '–', '●', '•', '(', ')', '[', ']', '"'];

fn is_secret_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let is_private_ssh_key = lower.starts_with("id_") && !lower.ends_with(".pub");
    lower == ".env"
        || lower.starts_with(".env.")
        || is_private_ssh_key
        || SECRET_FILE_NAMES.contains(&lower.as_str())
        || SECRET_EXTENSIONS
            .iter()
            .any(|extension| lower.len() > extension.len() && lower.ends_with(extension))
}

/// Whether a window title names a file that holds secrets, such as
/// `.env - app - Visual Studio Code` or `id_ed25519 (~/.ssh) - gedit`. Such a
/// window keeps only [`super::secret_names`] of its text.
pub fn is_secret_document(title: &str) -> bool {
    title
        .split(|c: char| c.is_whitespace() || TITLE_SEPARATORS.contains(&c))
        .filter(|token| !token.is_empty())
        .any(is_secret_file_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_files_in_titles_are_found() {
        for title in [
            ".env - app - Visual Studio Code",
            "● .env.local - web - Visual Studio Code",
            "prod.env — Kate",
            "server.pem - gedit",
            "id_ed25519 (~/.ssh) - gedit",
            "nvim ~/.aws/credentials",
        ] {
            assert!(is_secret_document(title), "{title}");
        }
    }

    #[test]
    fn ordinary_titles_pass() {
        for title in [
            "main.rs - suja - Visual Studio Code",
            "id_ed25519.pub - gedit",
            "Environment variables - Docs",
            ".envrc - Kate",
            "keys.md - notes",
        ] {
            assert!(!is_secret_document(title), "{title}");
        }
    }
}
