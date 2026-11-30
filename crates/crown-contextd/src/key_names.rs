//! The names in the key file that the focused window shows, read from disk, so a `.env` gives
//! `OPENAI_API_KEY=` or `OPENAI_API_KEY=<secret>` without OCR. Only names leave this module:
//! each value goes in the same step that reads its line, and the bytes of the file are zeroed
//! before they are freed. A file of key material, such as `id_ed25519` or `server.pem`, gives
//! only [`KEY_FILE_OPEN`].

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use context_core::WindowRecord;
use context_policy::{is_secret_document, secret_names};

/// More than any `.env` holds. A larger file is not a key file and is not read.
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
pub(crate) const KEY_FILE_OPEN: &str = "key file open";
const KEY_MATERIAL_EXTENSIONS: [&str; 4] = [".pem", ".key", ".p12", ".pfx"];

#[derive(Debug)]
pub(crate) struct KeyNames {
    home: Option<String>,
    last_read: Option<(PathBuf, SystemTime)>,
}

impl Default for KeyNames {
    fn default() -> Self {
        Self {
            home: std::env::var("HOME").ok(),
            last_read: None,
        }
    }
}

impl KeyNames {
    /// The names of the key file that `window` shows, once for each change of the file.
    pub(crate) fn read_for(&mut self, window: &WindowRecord) -> Option<Vec<String>> {
        if !is_secret_document(&window.title) {
            return None;
        }
        let Some(path) = context_engine::editor_file(window, self.home.as_deref()) else {
            tracing::debug!(
                title = %window.title,
                pid = window.pid,
                directories = ?context_engine::working_directories(window.pid),
                "a key file title, but no file was found below the folders of its processes"
            );
            return None;
        };
        let metadata = std::fs::metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > MAX_KEY_FILE_BYTES {
            return None;
        }
        let stamp = (path, metadata.modified().ok()?);
        if self.last_read.as_ref() == Some(&stamp) {
            return None;
        }
        let names = names_in(&stamp.0);
        self.last_read = Some(stamp);
        Some(names)
    }

    /// Lets the next read give the names again, as when the window gets the focus again and
    /// a new segment opens for it.
    pub(crate) fn forget_last_read(&mut self) {
        self.last_read = None;
    }
}

fn names_in(path: &Path) -> Vec<String> {
    if is_key_material(path) {
        return vec![KEY_FILE_OPEN.to_owned()];
    }
    let Ok(mut bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let names =
        std::str::from_utf8(&bytes).map_or_else(|_| Vec::new(), |text| secret_names(text.lines()));
    bytes.fill(0);
    names
}

fn is_key_material(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    (lower.starts_with("id_") && !lower.ends_with(".pub"))
        || KEY_MATERIAL_EXTENSIONS
            .iter()
            .any(|extension| lower.ends_with(extension))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const VALUES: [&str; 3] = [
        "nvapi-AbCdEfGhIjKlMnOpQrStUvWxYz012345",
        "sk-proj-AbCdEfGhIjKlMnOpQrSt",
        "hunter2",
    ];

    fn fixture(name: &str, contents: &str) -> (PathBuf, WindowRecord) {
        let dir = std::env::temp_dir().join(format!("key-names-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        let window = WindowRecord {
            title: format!("{name} ({}) - gedit", dir.display()),
            ..WindowRecord::default()
        };
        (dir, window)
    }

    #[test]
    fn an_env_file_gives_names_and_no_value_byte() {
        let contents = format!(
            "# keys\nNVIDIA_NIM_API_KEY={}\nexport OPENAI_API_KEY=\"{}\"\nANTHROPIC_API_KEY=\nDB_PASSWORD={}\n",
            VALUES[0], VALUES[1], VALUES[2]
        );
        let (dir, window) = fixture(".env", &contents);
        let names = KeyNames::default().read_for(&window).unwrap();
        assert_eq!(
            names,
            [
                "NVIDIA_NIM_API_KEY=<secret>",
                "OPENAI_API_KEY=<secret>",
                "ANTHROPIC_API_KEY=<empty>",
                "DB_PASSWORD=<secret>",
            ]
        );
        let joined = names.join("\n");
        assert!(VALUES.iter().all(|value| !joined.contains(value)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_material_gives_only_that_a_key_file_is_open() {
        let (dir, window) = fixture("id_ed25519", "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n");
        assert_eq!(
            KeyNames::default().read_for(&window).unwrap(),
            [KEY_FILE_OPEN]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unchanged_file_is_read_once() {
        let (dir, window) = fixture(".env.local", "KEY=\n");
        let mut names = KeyNames::default();
        assert!(names.read_for(&window).is_some());
        assert!(names.read_for(&window).is_none());
        names.forget_last_read();
        assert!(names.read_for(&window).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_ordinary_file_is_never_read() {
        let (dir, window) = fixture("notes.txt", "OPENAI_API_KEY=sk-proj-AbCdEfGhIjKlMnOpQrSt\n");
        assert!(KeyNames::default().read_for(&window).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
