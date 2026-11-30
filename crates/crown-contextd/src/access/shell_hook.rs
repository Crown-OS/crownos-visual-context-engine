//! The one program that may report shell commands: the CrownOS shell hook runs
//! `/usr/bin/crown-context shell-hook` after each command.

use crownos_ipc::Caller;

use super::Grants;

const SHELL_HOOK_PROGRAM: &str = "/usr/bin/crown-context";
/// Debug builds also accept the programs in this variable, separated by `:`, so that a nested
/// test can report commands from a build directory.
#[cfg(debug_assertions)]
const DEBUG_SHELL_HOOK_PROGRAMS_VARIABLE: &str = "CROWN_CONTEXT_DEBUG_SHELL_HOOK_PROGRAMS";

pub(crate) fn is_shell_hook(grants: &Grants, caller: Caller<'_>) -> bool {
    if grants.is_program(caller, SHELL_HOOK_PROGRAM) {
        return true;
    }
    #[cfg(debug_assertions)]
    if let Ok(programs) = std::env::var(DEBUG_SHELL_HOOK_PROGRAMS_VARIABLE) {
        return programs
            .split(':')
            .filter(|program| !program.is_empty())
            .any(|program| grants.is_program(caller, program));
    }
    false
}
