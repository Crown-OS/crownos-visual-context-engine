//! HTTP/1.1 to a llama-server child over its UNIX socket. The calls block, because the model
//! layer calls the backends from blocking threads. Each call opens its own connection and
//! closes it at the end, so the server stops a generation when its caller stops reading.

use std::future::Future;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bytes::Bytes;
use context_infer::InferError;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::UnixStream;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::util::error::backend_error;
use crate::util::sse::EventReader;

/// llama-server answers 503 while it loads the model.
const BUSY_RETRY: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(crate) struct SocketClient {
    socket: PathBuf,
    runtime: Runtime,
}

impl SocketClient {
    pub(crate) fn new(socket: PathBuf) -> Result<Self, InferError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| backend_error("starting the HTTP runtime", error))?;
        Ok(Self { socket, runtime })
    }

    /// The status of `GET path`, or `None` while the server does not answer.
    pub(crate) fn status(&self, path: &str, timeout: Duration) -> Option<StatusCode> {
        let deadline = Instant::now() + timeout;
        self.runtime
            .block_on(within(deadline, async {
                let exchange =
                    Exchange::open(&self.socket, request(Method::GET, path, None)?).await?;
                let status = exchange.response.status();
                exchange.close().await;
                Ok(status)
            }))
            .ok()
    }

    pub(crate) fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        deadline: Instant,
    ) -> Result<T, InferError> {
        self.json_exchange(request(Method::GET, path, None)?, deadline)
    }

    pub(crate) fn post_json<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
        deadline: Instant,
    ) -> Result<T, InferError> {
        self.json_exchange(request(Method::POST, path, Some(json(body)?))?, deadline)
    }

    /// Posts `body` and gives each server-sent event to `on_event` until it breaks, the stream
    /// ends or `deadline` passes.
    pub(crate) fn post_events(
        &self,
        path: &str,
        body: &impl Serialize,
        deadline: Instant,
        on_event: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<(), InferError> {
        let request = request(Method::POST, path, Some(json(body)?))?;
        self.runtime.block_on(within(deadline, async {
            let mut exchange = Exchange::open(&self.socket, request).await?;
            let read = read_events(&mut exchange, on_event).await;
            exchange.close().await;
            read
        }))
    }

    fn json_exchange<T: DeserializeOwned>(
        &self,
        request: Request<Full<Bytes>>,
        deadline: Instant,
    ) -> Result<T, InferError> {
        let path = request.uri().path().to_owned();
        let body = self.runtime.block_on(within(deadline, async {
            let mut exchange = Exchange::open(&self.socket, request).await?;
            let body = exchange.read_success().await;
            exchange.close().await;
            body
        }))?;
        serde_json::from_slice(&body)
            .map_err(|error| backend_error(&format!("reading the answer of {path}"), error))
    }
}

/// One request on its own connection.
struct Exchange {
    response: Response<Incoming>,
    connection: JoinHandle<()>,
}

impl Exchange {
    async fn open(socket: &Path, request: Request<Full<Bytes>>) -> Result<Self, InferError> {
        let stream = UnixStream::connect(socket)
            .await
            .map_err(|error| backend_error("connecting to llama-server", error))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|error| backend_error("starting HTTP with llama-server", error))?;
        let connection = tokio::spawn(async move {
            if let Err(error) = connection.await {
                tracing::debug!(%error, "the llama-server connection ended");
            }
        });
        let response = sender
            .send_request(request)
            .await
            .map_err(|error| backend_error("sending to llama-server", error));
        match response {
            Ok(response) => Ok(Self {
                response,
                connection,
            }),
            Err(error) => {
                connection.abort();
                Err(error)
            }
        }
    }

    /// The whole body of a successful answer.
    async fn read_success(&mut self) -> Result<Bytes, InferError> {
        let status = self.response.status();
        let body = self.read_body().await?;
        check_status(status, &body)?;
        Ok(body)
    }

    async fn read_body(&mut self) -> Result<Bytes, InferError> {
        let mut body = Vec::new();
        while let Some(frame) = self.response.body_mut().frame().await {
            let frame = frame.map_err(|error| backend_error("reading from llama-server", error))?;
            if let Ok(data) = frame.into_data() {
                body.extend_from_slice(&data);
            }
        }
        Ok(body.into())
    }

    /// Closes the connection, so the server sees that nobody reads any more.
    async fn close(self) {
        drop(self.response);
        self.connection.abort();
        let _ = self.connection.await;
    }
}

async fn read_events(
    exchange: &mut Exchange,
    on_event: &mut dyn FnMut(&str) -> ControlFlow<()>,
) -> Result<(), InferError> {
    let status = exchange.response.status();
    if !status.is_success() {
        let body = exchange.read_body().await?;
        return check_status(status, &body);
    }
    let mut reader = EventReader::default();
    while let Some(frame) = exchange.response.body_mut().frame().await {
        let frame = frame.map_err(|error| backend_error("reading from llama-server", error))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        for payload in reader.push(&data) {
            if on_event(&payload).is_break() {
                return Ok(());
            }
        }
    }
    Ok(())
}

async fn within<T>(
    deadline: Instant,
    work: impl Future<Output = Result<T, InferError>>,
) -> Result<T, InferError> {
    tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), work)
        .await
        .unwrap_or(Err(InferError::Timeout))
}

fn request(
    method: Method,
    path: &str,
    body: Option<Vec<u8>>,
) -> Result<Request<Full<Bytes>>, InferError> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(hyper::header::HOST, "llama-server");
    if body.is_some() {
        builder = builder.header(hyper::header::CONTENT_TYPE, "application/json");
    }
    builder
        .body(Full::new(body.unwrap_or_default().into()))
        .map_err(|error| backend_error("making the request", error))
}

fn json(body: &impl Serialize) -> Result<Vec<u8>, InferError> {
    serde_json::to_vec(body).map_err(|error| backend_error("writing the request", error))
}

/// 503 is `Busy`. A request that does not fit the context is `Unavailable`, so that the router
/// tries the next candidate; another refused request is `InvalidInput`.
fn check_status(status: StatusCode, body: &[u8]) -> Result<(), InferError> {
    if status.is_success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(body);
    let message = format!("llama-server answered {status}: {}", detail.trim());
    if status == StatusCode::SERVICE_UNAVAILABLE {
        Err(InferError::Busy {
            retry_after: BUSY_RETRY,
        })
    } else if status.is_client_error() && detail.contains("context") {
        Err(InferError::Unavailable(message.into()))
    } else if status.is_client_error() {
        Err(InferError::InvalidInput(message))
    } else {
        Err(InferError::Backend(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_that_does_not_fit_is_unavailable_and_loading_is_busy() {
        let too_long =
            br#"{"error":{"code":400,"message":"the request exceeds the available context size"}}"#;
        assert!(matches!(
            check_status(StatusCode::BAD_REQUEST, too_long),
            Err(InferError::Unavailable(_))
        ));
        assert!(matches!(
            check_status(StatusCode::BAD_REQUEST, b"bad schema"),
            Err(InferError::InvalidInput(_))
        ));
        assert!(matches!(
            check_status(StatusCode::SERVICE_UNAVAILABLE, b"Loading model"),
            Err(InferError::Busy { .. })
        ));
        assert!(check_status(StatusCode::OK, b"{}").is_ok());
    }
}
