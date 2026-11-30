//! What the shell hook reports after each command.

use serde::{Deserialize, Serialize};

/// One finished shell command. `head` is the program and its subcommand only, such as
/// `cargo test`; the hook never sends the arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandReport {
    pub head: String,
    pub directory: String,
    pub exit_code: i32,
    pub duration_ms: u64,
}
