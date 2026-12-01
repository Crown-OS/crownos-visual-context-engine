//! Starts child processes that end with this process.
//!
//! Each child gets `PR_SET_PDEATHSIG` through `setpriv --pdeathsig KILL`, so the kernel kills
//! it when its parent ends, also after a crash. The kernel sends the signal when the thread
//! that started the child ends, not the process. So all children start from one thread that
//! lives as long as the process.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;

const SETPRIV: &str = "setpriv";

/// A program to start, with the file that gets its output.
#[derive(Debug)]
pub(crate) struct TiedCommand {
    pub(crate) program: PathBuf,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) log: File,
}

type SpawnRequest = (TiedCommand, Sender<io::Result<Child>>);

static KEEPER: OnceLock<Mutex<Sender<SpawnRequest>>> = OnceLock::new();

/// Starts `command` from the keeper thread.
pub(crate) fn spawn_tied(command: TiedCommand) -> io::Result<Child> {
    let keeper = KEEPER.get_or_init(start_keeper);
    let (reply, answer) = channel();
    keeper
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .send((command, reply))
        .map_err(|_| io::Error::other("the process keeper thread ended"))?;
    answer
        .recv()
        .map_err(|_| io::Error::other("the process keeper thread ended"))?
}

fn start_keeper() -> Mutex<Sender<SpawnRequest>> {
    let (requests, incoming) = channel::<SpawnRequest>();
    let started = thread::Builder::new()
        .name("process-keeper".into())
        .spawn(move || {
            for (command, reply) in incoming {
                let _ = reply.send(spawn(command));
            }
        });
    if let Err(error) = started {
        tracing::error!(%error, "starting the process keeper thread");
    }
    Mutex::new(requests)
}

fn spawn(command: TiedCommand) -> io::Result<Child> {
    let errors = command.log.try_clone()?;
    Command::new(SETPRIV)
        .args(["--pdeathsig", "KILL", "--"])
        .arg(&command.program)
        .args(&command.arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::from(command.log))
        .stderr(Stdio::from(errors))
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_starts_from_the_keeper_thread_and_runs() -> io::Result<()> {
        let log = tempfile::tempfile()?;
        let mut child = spawn_tied(TiedCommand {
            program: "true".into(),
            arguments: Vec::new(),
            log,
        })?;
        assert!(child.wait()?.success());
        Ok(())
    }
}
