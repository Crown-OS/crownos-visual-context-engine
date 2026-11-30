//! The file an editor window shows, from its title and the working directories of its
//! processes. Editors put only the file name and the folder name in the title, such as
//! `.env - web - Visual Studio Code`, and run their language servers and terminals in the
//! folder.

use std::path::{Path, PathBuf};

use context_core::WindowRecord;

use crate::utils::process_tree::working_directories;

const TITLE_SEPARATORS: [&str; 3] = [" - ", " — ", " – "];
const DIRTY_MARKERS: [char; 3] = ['●', '•', '*'];
/// Folders a file search never goes into.
const SKIPPED_FOLDERS: [&str; 4] = [".git", "node_modules", "target", ".venv"];
const SEARCH_DEPTH: usize = 3;
const SEARCH_ENTRIES: usize = 2_000;

/// What a title says about its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleFile {
    pub name: String,
    /// A folder the title writes out, such as gedit's `(~/.ssh)`.
    pub directory: Option<String>,
    /// The folder name only, such as VS Code's root name.
    pub folder: Option<String>,
}

pub fn title_file(title: &str, home: Option<&str>) -> Option<TitleFile> {
    let title = title.trim_start_matches(|c: char| DIRTY_MARKERS.contains(&c) || c.is_whitespace());
    let parts: Vec<&str> = TITLE_SEPARATORS
        .iter()
        .find(|separator| title.contains(**separator))
        .map_or_else(|| vec![title], |separator| title.split(separator).collect());
    let head = parts.first()?.trim();
    let (name, directory) = match head.split_once(" (") {
        Some((name, rest)) => (
            name.trim(),
            rest.strip_suffix(')').map(|dir| expand(dir, home)),
        ),
        None => (head, None),
    };
    let (name, directory) = match name.rsplit_once('/') {
        Some((dir, file)) if name.starts_with('/') || name.starts_with('~') => {
            (file, expand(dir, home))
        }
        _ => (name, directory.flatten()),
    };
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    let folder = (parts.len() >= 3)
        .then(|| parts.get(1).map(|folder| folder.trim().to_owned()))
        .flatten();
    Some(TitleFile {
        name: name.to_owned(),
        directory,
        folder,
    })
}

fn expand(path: &str, home: Option<&str>) -> Option<String> {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) => Some(format!("{home}{rest}")),
        (Some(_), None) => None,
        (None, _) => path.starts_with('/').then(|| path.to_owned()),
    }
}

/// The file the window shows, when it exists on disk.
pub fn editor_file(window: &WindowRecord, home: Option<&str>) -> Option<PathBuf> {
    let title = title_file(&window.title, home)?;
    if let Some(directory) = &title.directory {
        let path = Path::new(directory).join(&title.name);
        return path.is_file().then_some(path);
    }
    let directories = working_directories(window.pid);
    let roots: Vec<&PathBuf> = match &title.folder {
        Some(folder) => directories
            .iter()
            .filter(|directory| {
                directory
                    .file_name()
                    .is_some_and(|name| name == folder.as_str())
            })
            .collect(),
        None => directories.iter().take(1).collect(),
    };
    roots
        .into_iter()
        .find_map(|root| find_below(root, &title.name))
}

fn find_below(root: &Path, name: &str) -> Option<PathBuf> {
    let mut entries_seen = 0;
    let mut level = vec![root.to_path_buf()];
    for _ in 0..=SEARCH_DEPTH {
        let mut next = Vec::new();
        for directory in level {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                entries_seen += 1;
                if entries_seen > SEARCH_ENTRIES {
                    return None;
                }
                let skipped = entry
                    .file_name()
                    .to_str()
                    .is_none_or(|folder| SKIPPED_FOLDERS.contains(&folder));
                if !skipped && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    next.push(entry.path());
                }
            }
        }
        level = next;
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn titles_give_the_file_and_its_folder() {
        assert_eq!(
            title_file("● .env - web - Visual Studio Code", None),
            Some(TitleFile {
                name: ".env".into(),
                directory: None,
                folder: Some("web".into()),
            })
        );
        assert_eq!(
            title_file("id_ed25519 (~/.ssh) - gedit", Some("/home/u")),
            Some(TitleFile {
                name: "id_ed25519".into(),
                directory: Some("/home/u/.ssh".into()),
                folder: None,
            })
        );
        assert_eq!(
            title_file("~/.aws/credentials - Kate", Some("/home/u")).map(|file| file.directory),
            Some(Some("/home/u/.aws".into()))
        );
        assert_eq!(title_file("Welcome to Firefox", None), None);
    }

    #[test]
    fn a_vs_code_title_finds_the_file_through_a_child_process() {
        let root = std::env::temp_dir().join(format!("editor-child-{}", std::process::id()));
        let app = root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join(".env"), "KEY=").unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .current_dir(&app)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let window = WindowRecord {
            title: ".env - app - Visual Studio Code".into(),
            pid: i32::try_from(std::process::id()).unwrap(),
            ..WindowRecord::default()
        };
        let found = editor_file(&window, None);
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, Some(app.join(".env")));
    }

    #[test]
    fn the_file_is_found_below_the_folder_of_a_process() {
        let root = std::env::temp_dir().join(format!("editor-file-{}", std::process::id()));
        let app = root.join("web").join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join(".env"), "KEY=").unwrap();
        assert_eq!(
            find_below(&root.join("web"), ".env"),
            Some(app.join(".env"))
        );
        assert_eq!(find_below(&root.join("web"), "missing.txt"), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
