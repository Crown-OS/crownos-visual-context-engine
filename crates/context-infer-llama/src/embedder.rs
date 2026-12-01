use std::time::{Duration, Instant};

use context_infer::registry::Artifact;
use context_infer::{Embed, EmbedPurpose, EmbedSpace, Embeddings, InferError, LoadSpec};
use serde::{Deserialize, Serialize};

use crate::backend::LlamaBackendHost;
use crate::server::{EMBEDDING_TOKENS, LlamaServer, ServerRole};

/// The embedding trait has no deadline; a batch gets this much.
const EMBED_TIMEOUT: Duration = Duration::from_secs(120);

/// A GGUF embedding model in its own llama-server; the pooling comes from the file.
#[derive(Debug)]
pub struct GgufEmbedder {
    server: LlamaServer,
    space: EmbedSpace,
    query_prefix: String,
    document_prefix: String,
}

impl GgufEmbedder {
    pub(crate) fn load(host: &LlamaBackendHost, spec: &LoadSpec<'_>) -> Result<Self, InferError> {
        let Artifact::Gguf { model, .. } = spec.artifact else {
            return Err(InferError::Unavailable(
                "a GGUF artifact for embedding".into(),
            ));
        };
        let space = spec.embed_space().ok_or_else(|| {
            InferError::Unavailable(format!("the dimensions of {}", spec.model_id).into())
        })?;
        Ok(Self {
            server: host.start_server(
                &spec.models_dir.join(&model.path),
                ServerRole::Embedding,
                spec.device,
            )?,
            space,
            query_prefix: spec.model.query_prefix.clone(),
            document_prefix: spec.model.document_prefix.clone(),
        })
    }

    /// The tokens of `text`, cut to the length an embedding reads.
    fn tokens(&self, text: &str, deadline: Instant) -> Result<Vec<i32>, InferError> {
        let answer: TokenizeResponse = self.server.client().post_json(
            "/tokenize",
            &TokenizeRequest {
                content: text,
                add_special: true,
                parse_special: true,
            },
            deadline,
        )?;
        let mut tokens = answer.tokens;
        tokens.truncate(EMBEDDING_TOKENS);
        Ok(tokens)
    }
}

#[derive(Serialize)]
struct TokenizeRequest<'a> {
    content: &'a str,
    add_special: bool,
    parse_special: bool,
}

#[derive(Deserialize)]
struct TokenizeResponse {
    tokens: Vec<i32>,
}

#[derive(Serialize)]
struct EmbeddingRequest {
    input: Vec<Vec<i32>>,
}

#[derive(Deserialize)]
struct EmbeddingResponse {
    data: Vec<EmbeddingRow>,
}

#[derive(Deserialize)]
struct EmbeddingRow {
    index: usize,
    embedding: Vec<f32>,
}

impl Embed for GgufEmbedder {
    fn space(&self) -> &EmbedSpace {
        &self.space
    }

    fn embed(&self, texts: &[String], purpose: EmbedPurpose) -> Result<Embeddings, InferError> {
        let deadline = Instant::now() + EMBED_TIMEOUT;
        let prefix = match purpose {
            EmbedPurpose::Query => &self.query_prefix,
            EmbedPurpose::Document => &self.document_prefix,
        };
        let input = texts
            .iter()
            .map(|text| self.tokens(&format!("{prefix}{text}"), deadline))
            .collect::<Result<Vec<_>, _>>()?;
        let mut answer: EmbeddingResponse = self.server.client().post_json(
            "/v1/embeddings",
            &EmbeddingRequest { input },
            deadline,
        )?;
        if answer.data.len() != texts.len() {
            return Err(InferError::Backend(format!(
                "{} vectors for {} texts",
                answer.data.len(),
                texts.len()
            )));
        }
        answer.data.sort_by_key(|row| row.index);
        let dimensions = self.space.dimensions as usize;
        let mut embeddings = Embeddings {
            dimensions,
            values: Vec::with_capacity(texts.len() * dimensions),
        };
        for row in &answer.data {
            embeddings.push_normalized(&row.embedding);
        }
        Ok(embeddings)
    }
}
