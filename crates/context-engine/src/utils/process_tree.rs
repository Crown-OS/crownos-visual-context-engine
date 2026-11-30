//! The working directories of a process and its descendants, read from `/proc`.

use std::collections::VecDeque;
use std::path::PathBuf;

/// More processes than an editor with its language servers and terminals runs.
const MAX_PROCESSES: usize = 64;

/// The working directory of `pid` first, then those of its descendants, breadth first, without
/// repeats. Processes that end while they are read are skipped.
pub(crate) fn working_directories(pid: i32) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if pid <= 0 {
        return directories;
    }
    let mut queue = VecDeque::from([pid]);
    let mut visited = 0;
    while let Some(next) = queue.pop_front() {
        visited += 1;
        if visited > MAX_PROCESSES {
            break;
        }
        if let Ok(directory) = std::fs::read_link(format!("/proc/{next}/cwd"))
            && !directories.contains(&directory)
        {
            directories.push(directory);
        }
        queue.extend(children(next));
    }
    directories
}

fn children(pid: i32) -> Vec<i32> {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    tasks
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|list| {
            list.split_whitespace()
                .filter_map(|child| child.parse().ok())
                .collect::<Vec<i32>>()
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn this_process_gives_its_own_directory_first() {
        let directories = working_directories(i32::try_from(std::process::id()).unwrap());
        assert_eq!(directories.first(), Some(&std::env::current_dir().unwrap()));
    }

    #[test]
    fn no_process_gives_nothing() {
        assert!(working_directories(0).is_empty());
    }
}
