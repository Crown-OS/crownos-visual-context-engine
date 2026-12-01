//! One llama-server child process for one model. It listens on a UNIX socket in a private
//! directory, so it needs no network, and it ends when the model unloads or this process ends.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use context_infer::InferError;
use hyper::StatusCode;
use tempfile::TempDir;

use crate::devices::Placement;
use crate::util::error::backend_error;
use crate::util::http::SocketClient;
use crate::util::process_keeper::{TiedCommand, spawn_tied};

/// A large model on a slow disk can take minutes to load.
const LOAD_TIMEOUT: Duration = Duration::from_secs(300);
const READY_POLL: Duration = Duration::from_millis(200);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const GENERATION_CONTEXT_TOKENS: u32 = 8192;
/// The longest text an embedding reads; the rest of a longer text is cut off.
pub(crate) const EMBEDDING_TOKENS: usize = 512;
const SOCKET_NAME: &str = "llama-server.sock";
const LOG_NAME: &str = "llama-server.log";
const LOG_TAIL_LINES: usize = 20;
/// Warnings and errors only, so that the log stays small in a long session.
const LOG_VERBOSITY: &str = "2";

/// What the server does with its model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServerRole {
    /// Chat completions, with a vision projector when the model has one.
    Generation {
        projector: Option<PathBuf>,
    },
    Embedding,
}

#[derive(Debug)]
pub(crate) struct ServerSpec<'a> {
    pub(crate) program: &'a Path,
    pub(crate) model: &'a Path,
    pub(crate) role: ServerRole,
    pub(crate) placement: Placement,
}

#[derive(Debug)]
pub(crate) struct LlamaServer {
    client: SocketClient,
    child: Child,
    directory: TempDir,
}

impl LlamaServer {
    /// Starts the server and waits until its model is loaded.
    pub(crate) fn start(spec: &ServerSpec<'_>) -> Result<Self, InferError> {
        let projector = match &spec.role {
            ServerRole::Generation { projector } => projector.as_deref(),
            ServerRole::Embedding => None,
        };
        for file in std::iter::once(spec.model).chain(projector) {
            if !file.is_file() {
                return Err(InferError::Unavailable(
                    format!("the model file {}", file.display()).into(),
                ));
            }
        }
        let directory = tempfile::Builder::new()
            .prefix("crown-llama-")
            .tempdir()
            .map_err(|error| backend_error("making the llama-server directory", error))?;
        let socket = directory.path().join(SOCKET_NAME);
        let log = File::create(directory.path().join(LOG_NAME))
            .map_err(|error| backend_error("making the llama-server log", error))?;
        let child = spawn_tied(TiedCommand {
            program: spec.program.to_path_buf(),
            arguments: server_arguments(spec, &socket),
            log,
        })
        .map_err(|error| {
            InferError::Unavailable(
                format!("llama-server at {}: {error}", spec.program.display()).into(),
            )
        })?;
        let mut server = Self {
            client: SocketClient::new(socket)?,
            child,
            directory,
        };
        server.wait_until_ready()?;
        Ok(server)
    }

    pub(crate) const fn client(&self) -> &SocketClient {
        &self.client
    }

    fn wait_until_ready(&mut self) -> Result<(), InferError> {
        let deadline = Instant::now() + LOAD_TIMEOUT;
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(InferError::Backend(format!(
                    "llama-server stopped ({status}) while it loaded the model: {}",
                    self.log_tail()
                )));
            }
            if self.client.status("/health", HEALTH_TIMEOUT) == Some(StatusCode::OK) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(InferError::Backend(format!(
                    "llama-server did not load the model in {} s: {}",
                    LOAD_TIMEOUT.as_secs(),
                    self.log_tail()
                )));
            }
            thread::sleep(READY_POLL);
        }
    }

    fn log_tail(&self) -> String {
        let log = fs::read_to_string(self.directory.path().join(LOG_NAME)).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        lines
            .get(lines.len().saturating_sub(LOG_TAIL_LINES)..)
            .unwrap_or_default()
            .join("\n")
    }
}

impl Drop for LlamaServer {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            tracing::debug!(%error, "stopping llama-server");
        }
        let _ = self.child.wait();
    }
}

fn server_arguments(spec: &ServerSpec<'_>, socket: &Path) -> Vec<OsString> {
    let threads = background_threads().to_string();
    let mut arguments: Vec<OsString> = vec![
        "--model".into(),
        spec.model.into(),
        "--host".into(),
        socket.into(),
        "--threads".into(),
        threads.clone().into(),
        "--threads-batch".into(),
        threads.into(),
        "--parallel".into(),
        "1".into(),
        "--offline".into(),
        "--log-verbosity".into(),
        LOG_VERBOSITY.into(),
    ];
    match &spec.placement {
        Placement::Cpu => arguments.extend(
            ["--device", "none", "--n-gpu-layers", "0"]
                .into_iter()
                .map(OsString::from),
        ),
        Placement::Gpu(device) => arguments.extend(
            ["--device", device.as_str(), "--n-gpu-layers", "all"]
                .into_iter()
                .map(OsString::from),
        ),
    }
    match &spec.role {
        ServerRole::Generation { projector } => {
            let context = GENERATION_CONTEXT_TOKENS.to_string();
            arguments.extend(
                ["--ctx-size", context.as_str(), "--reasoning", "off"]
                    .into_iter()
                    .map(OsString::from),
            );
            if let Some(projector) = projector {
                arguments.extend(["--mmproj".into(), projector.into()]);
                if spec.placement == Placement::Cpu {
                    arguments.push("--no-mmproj-offload".into());
                }
            }
        }
        ServerRole::Embedding => {
            let tokens = EMBEDDING_TOKENS.to_string();
            arguments.push("--embedding".into());
            for option in ["--ctx-size", "--batch-size", "--ubatch-size"] {
                arguments.extend([option.into(), tokens.as_str().into()]);
            }
        }
    }
    arguments
}

/// Half the cores: inference runs in the background of an interactive desktop.
fn background_threads() -> usize {
    thread::available_parallelism().map_or(1, |cores| (cores.get() / 2).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(arguments: &[OsString]) -> String {
        arguments
            .iter()
            .map(|argument| argument.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_vision_model_on_the_cpu_keeps_its_projector_on_the_cpu() {
        let spec = ServerSpec {
            program: Path::new("llama-server"),
            model: Path::new("/models/vl.gguf"),
            role: ServerRole::Generation {
                projector: Some("/models/mmproj.gguf".into()),
            },
            placement: Placement::Cpu,
        };
        let arguments = joined(&server_arguments(
            &spec,
            Path::new("/run/x/llama-server.sock"),
        ));
        assert!(arguments.contains("--model /models/vl.gguf --host /run/x/llama-server.sock"));
        assert!(arguments.contains("--device none --n-gpu-layers 0"));
        assert!(arguments.contains("--ctx-size 8192 --reasoning off"));
        assert!(arguments.contains("--mmproj /models/mmproj.gguf --no-mmproj-offload"));
    }

    #[test]
    fn an_embedding_model_on_a_gpu_reads_at_most_the_embedding_tokens() {
        let spec = ServerSpec {
            program: Path::new("llama-server"),
            model: Path::new("/models/embed.gguf"),
            role: ServerRole::Embedding,
            placement: Placement::Gpu("Vulkan0".into()),
        };
        let arguments = joined(&server_arguments(
            &spec,
            Path::new("/run/x/llama-server.sock"),
        ));
        assert!(arguments.contains("--device Vulkan0 --n-gpu-layers all"));
        assert!(
            arguments.contains("--embedding --ctx-size 512 --batch-size 512 --ubatch-size 512")
        );
        assert!(!arguments.contains("--mmproj"));
    }
}
