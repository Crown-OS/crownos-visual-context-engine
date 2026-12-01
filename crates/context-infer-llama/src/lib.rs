//! The llama.cpp backend: text and image generation with JSON schemas, and GGUF text
//! embeddings. Each loaded model runs in its own `llama-server` child process from the
//! `llama-cpp` package, on a UNIX socket in a private directory. The ggml device modules
//! (Vulkan, CUDA, ROCm, CPU variants) are separate packages that llama-server loads at run
//! time, so one build serves every vendor.

mod backend;
mod devices;
mod embedder;
mod generator;
mod server;
mod util;

pub use backend::{DEFAULT_LLAMA_SERVER, LlamaBackendHost};
pub use embedder::GgufEmbedder;
pub use generator::GgufGenerator;
