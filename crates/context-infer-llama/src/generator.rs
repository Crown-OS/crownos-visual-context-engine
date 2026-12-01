use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use context_infer::registry::Artifact;
use context_infer::{
    GenRequest, Generate, GenerateCapabilities, Generation, InferError, LoadSpec, Media, Output,
    Role,
};
use serde::{Deserialize, Serialize};

use crate::backend::LlamaBackendHost;
use crate::server::{GENERATION_CONTEXT_TOKENS, LlamaServer, ServerRole};
use crate::util::png::encode_png;

const CHAT_PATH: &str = "/v1/chat/completions";
const PROPERTIES_TIMEOUT: Duration = Duration::from_secs(10);
const END_OF_STREAM: &str = "[DONE]";

/// A GGUF language model in its own llama-server, with its vision projector when the registry
/// names one.
#[derive(Debug)]
pub struct GgufGenerator {
    server: LlamaServer,
    images: bool,
    context_tokens: u32,
}

impl GgufGenerator {
    pub(crate) fn load(host: &LlamaBackendHost, spec: &LoadSpec<'_>) -> Result<Self, InferError> {
        let Artifact::Gguf { model, mmproj, .. } = spec.artifact else {
            return Err(InferError::Unavailable(
                "a GGUF artifact for generation".into(),
            ));
        };
        let projector = mmproj.as_ref().map(|file| spec.models_dir.join(&file.path));
        let images = projector.is_some();
        let server = host.start_server(
            &spec.models_dir.join(&model.path),
            ServerRole::Generation { projector },
            spec.device,
        )?;
        let context_tokens = context_tokens(&server)?;
        Ok(Self {
            server,
            images,
            context_tokens,
        })
    }
}

#[derive(Deserialize)]
struct ModelList {
    data: Vec<ModelInfo>,
}

#[derive(Deserialize)]
struct ModelInfo {
    #[serde(default)]
    meta: Option<ModelMeta>,
}

#[derive(Deserialize)]
struct ModelMeta {
    n_ctx_train: u32,
}

/// The context of the server, but not more than the model was trained for.
fn context_tokens(server: &LlamaServer) -> Result<u32, InferError> {
    let models: ModelList = server
        .client()
        .get_json("/v1/models", Instant::now() + PROPERTIES_TIMEOUT)?;
    let trained = models
        .data
        .iter()
        .find_map(|model| model.meta.as_ref())
        .map_or(GENERATION_CONTEXT_TOKENS, |meta| meta.n_ctx_train);
    Ok(trained.clamp(1, GENERATION_CONTEXT_TOKENS))
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    messages: Vec<ChatMessage<'a>>,
    max_tokens: u32,
    temperature: f32,
    top_p: f32,
    seed: u32,
    stream: bool,
    stream_options: StreamOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<ResponseFormat<'a>>,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'static str,
    content: Vec<ContentPart<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentPart<'a> {
    Text { text: &'a str },
    ImageUrl { image_url: ImageUrl },
}

#[derive(Serialize)]
struct ImageUrl {
    url: String,
}

#[derive(Serialize)]
struct ResponseFormat<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    json_schema: NamedSchema<'a>,
}

#[derive(Serialize)]
struct NamedSchema<'a> {
    name: &'static str,
    schema: &'a serde_json::Value,
    strict: bool,
}

#[derive(Deserialize)]
struct ChatChunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct ChunkChoice {
    #[serde(default)]
    delta: Delta,
}

#[derive(Default, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    prompt_tokens: u32,
    completion_tokens: u32,
}

/// The images as `data:` URLs. Raw pixels become a PNG, because llama-server reads only
/// encoded images.
fn image_urls(media: &[Media]) -> Result<Vec<ImageUrl>, InferError> {
    media
        .iter()
        .map(|media| {
            let (mime, bytes) = match media {
                Media::Image(image) => ("image/png".into(), encode_png(image)?),
                Media::Encoded { mime, bytes } => (mime.to_string(), bytes.as_slice().to_vec()),
                Media::Pcm16k(_) => return Err(InferError::Unavailable("audio input".into())),
            };
            Ok(ImageUrl {
                url: format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
            })
        })
        .collect()
}

/// The chat messages; the images go with the last user message.
fn chat_messages<'a>(request: &'a GenRequest, images: Vec<ImageUrl>) -> Vec<ChatMessage<'a>> {
    let last_user = request
        .messages
        .iter()
        .rposition(|message| message.role == Role::User);
    let mut images = Some(images);
    request
        .messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let mut content = Vec::new();
            if Some(index) == last_user {
                content.extend(
                    images
                        .take()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|image_url| ContentPart::ImageUrl { image_url }),
                );
            }
            content.push(ContentPart::Text {
                text: &message.content,
            });
            ChatMessage {
                role: match message.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                },
                content,
            }
        })
        .collect()
}

impl Generate for GgufGenerator {
    fn capabilities(&self) -> GenerateCapabilities {
        GenerateCapabilities {
            images: self.images,
            json_schema: true,
            context_tokens: self.context_tokens,
        }
    }

    fn stream(
        &self,
        request: &GenRequest,
        on_text: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<Generation, InferError> {
        if !request.media.is_empty() && !self.images {
            return Err(InferError::Unavailable(
                "images for a model without a projector".into(),
            ));
        }
        let body = ChatRequest {
            messages: chat_messages(request, image_urls(&request.media)?),
            max_tokens: request.max_tokens,
            temperature: request.sampling.temperature.max(0.0),
            top_p: request.sampling.top_p,
            seed: request.sampling.seed,
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
            response_format: match &request.output {
                Output::Json(schema) => Some(ResponseFormat {
                    kind: "json_schema",
                    json_schema: NamedSchema {
                        name: "answer",
                        schema: schema.as_value(),
                        strict: true,
                    },
                }),
                Output::Text => None,
            },
        };
        let mut generation = Generation::default();
        let mut failure = None;
        self.server.client().post_events(
            CHAT_PATH,
            &body,
            request.job.deadline,
            &mut |payload| {
                if payload == END_OF_STREAM {
                    return ControlFlow::Break(());
                }
                match serde_json::from_str::<ChatChunk>(payload) {
                    Ok(chunk) => take_chunk(chunk, &mut generation, on_text, &mut failure),
                    Err(error) => {
                        failure = Some(InferError::Backend(format!(
                            "reading a llama-server event: {error}"
                        )));
                        ControlFlow::Break(())
                    }
                }
            },
        )?;
        match failure {
            Some(error) => Err(error),
            None => Ok(generation),
        }
    }
}

/// Adds the text of `chunk` and passes it on. The last chunk carries the token counts.
fn take_chunk(
    chunk: ChatChunk,
    generation: &mut Generation,
    on_text: &mut dyn FnMut(&str) -> ControlFlow<()>,
    failure: &mut Option<InferError>,
) -> ControlFlow<()> {
    if let Some(error) = chunk.error {
        *failure = Some(InferError::Backend(format!("llama-server: {error}")));
        return ControlFlow::Break(());
    }
    if let Some(usage) = chunk.usage {
        generation.prompt_tokens = usage.prompt_tokens;
        generation.generated_tokens = usage.completion_tokens;
    }
    for choice in chunk.choices {
        let Some(piece) = choice.delta.content.filter(|piece| !piece.is_empty()) else {
            continue;
        };
        generation.text.push_str(&piece);
        generation.generated_tokens += 1;
        if on_text(&piece).is_break() {
            return ControlFlow::Break(());
        }
    }
    ControlFlow::Continue(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(json: &str) -> Result<ChatChunk, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn collects_the_text_and_takes_the_counts_of_the_last_chunk() -> Result<(), serde_json::Error> {
        let mut generation = Generation::default();
        let mut failure = None;
        let mut seen = String::new();
        let mut on_text = |piece: &str| {
            seen.push_str(piece);
            ControlFlow::Continue(())
        };
        for json in [
            r#"{"choices":[{"delta":{"role":"assistant"}}]}"#,
            r#"{"choices":[{"delta":{"content":"{\"a\""}}]}"#,
            r#"{"choices":[{"delta":{"content":":1}"}}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":5}}"#,
        ] {
            let _ = take_chunk(chunk(json)?, &mut generation, &mut on_text, &mut failure);
        }
        assert!(failure.is_none());
        assert_eq!(seen, r#"{"a":1}"#);
        assert_eq!(generation.text, r#"{"a":1}"#);
        assert_eq!(
            (generation.prompt_tokens, generation.generated_tokens),
            (12, 5)
        );
        Ok(())
    }

    #[test]
    fn an_error_event_ends_the_stream_with_an_error() -> Result<(), serde_json::Error> {
        let mut generation = Generation::default();
        let mut failure = None;
        let flow = take_chunk(
            chunk(r#"{"error":{"code":500,"message":"out of memory"}}"#)?,
            &mut generation,
            &mut |_| ControlFlow::Continue(()),
            &mut failure,
        );
        assert!(flow.is_break());
        assert!(matches!(failure, Some(InferError::Backend(_))));
        Ok(())
    }
}
