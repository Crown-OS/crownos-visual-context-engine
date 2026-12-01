use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use context_infer::{Device, Embed, Generate, InferError, LoadSpec, Runtime, RuntimeBackend};
use crownos_config::system::ai::AiConfig;

use crate::devices::{Placement, ServerDevice, parse_device_list, placement};
use crate::embedder::GgufEmbedder;
use crate::generator::GgufGenerator;
use crate::server::{LlamaServer, ServerRole, ServerSpec};

/// Where the `llama-cpp` package installs the server. The ggml device modules (`ggml-vulkan`,
/// `ggml-cuda`, `ggml-hip`) load into it at run time.
pub const DEFAULT_LLAMA_SERVER: &str = "/usr/bin/llama-server";

/// llama.cpp through llama-server: one child process for each loaded model.
#[derive(Debug)]
pub struct LlamaBackendHost {
    program: PathBuf,
    devices: Vec<ServerDevice>,
    version: String,
    installed: Option<AiConfig>,
}

impl LlamaBackendHost {
    /// Reads the version and the devices of `program`, or of [`DEFAULT_LLAMA_SERVER`] when it
    /// is `None`. Fails when the program does not run.
    pub fn new(program: Option<&Path>) -> Result<Self, InferError> {
        let program = program.unwrap_or(Path::new(DEFAULT_LLAMA_SERVER));
        let version = run(program, "--version")?
            .lines()
            .find_map(|line| line.strip_prefix("version:"))
            .map(|version| version.trim().to_owned())
            .unwrap_or_default();
        let devices = parse_device_list(&run(program, "--list-devices")?);
        let installed = AiConfig::load().unwrap_or_else(|error| {
            tracing::warn!(%error, "reading the AI setup; using every device");
            None
        });
        Ok(Self {
            program: program.to_path_buf(),
            devices,
            version,
            installed,
        })
    }

    /// Starts the server for `model` on `device`.
    pub(crate) fn start_server(
        &self,
        model: &Path,
        role: ServerRole,
        device: Device,
    ) -> Result<LlamaServer, InferError> {
        let placement = self.placement(device).ok_or_else(|| {
            InferError::Unavailable(format!("the {device:?} device for llama.cpp").into())
        })?;
        LlamaServer::start(&ServerSpec {
            program: &self.program,
            model,
            role,
            placement,
        })
    }

    fn placement(&self, device: Device) -> Option<Placement> {
        placement(&self.devices, device)
    }
}

/// The output of `program argument`; llama-server prints to both streams.
fn run(program: &Path, argument: &str) -> Result<String, InferError> {
    let output = Command::new(program)
        .arg(argument)
        .output()
        .map_err(|error| {
            InferError::Unavailable(
                format!("llama-server at {}: {error}", program.display()).into(),
            )
        })?;
    if !output.status.success() {
        return Err(InferError::Unavailable(
            format!("llama-server {argument} ({})", output.status).into(),
        ));
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(text)
}

impl RuntimeBackend for LlamaBackendHost {
    fn runtime(&self) -> Runtime {
        Runtime::LlamaCpp
    }

    fn version(&self) -> String {
        let devices: Vec<String> = self
            .devices
            .iter()
            .map(|device| format!("{}={}", device.name, device.description))
            .collect();
        let nvidia = std::fs::read_to_string("/sys/module/nvidia/version").unwrap_or_default();
        format!(
            "llama-server {} [{}] nvidia {}",
            self.version,
            devices.join(","),
            nvidia.trim()
        )
    }

    fn probe(&self, device: Device) -> bool {
        let set_up = device == Device::Cpu
            || self
                .installed
                .as_ref()
                .is_none_or(|config| config.device_rank(device).is_some());
        Runtime::LlamaCpp.supports(device) && set_up && self.placement(device).is_some()
    }

    fn load_generator(&self, spec: &LoadSpec<'_>) -> Result<Arc<dyn Generate>, InferError> {
        Ok(Arc::new(GgufGenerator::load(self, spec)?))
    }

    fn load_embedder(&self, spec: &LoadSpec<'_>) -> Result<Arc<dyn Embed>, InferError> {
        Ok(Arc::new(GgufEmbedder::load(self, spec)?))
    }
}
