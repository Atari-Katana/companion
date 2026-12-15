//! Rig HTTP transport bridge over the shared [`DreadnoughtClient`] connection pool and cancellation token.
//!
//! 1. Responsibility: Implements `rig_core::http_client::HttpClientExt` and constructs `DynModel<Completion>`.
//! 2. Why it exists: Keeps Rig agent calls on the single shared Dreadnought HTTP pool with clean mid-run cancellation.
//! 3. Architectural boundaries: Service transport adapter; bridges `rig-core` to `companion-engine`.
//! 4. Dependencies: `rig-core`, `reqwest`, `http`, `bytes`, `futures`, `tokio`, `tokio-util`, `companion-engine`.
//! 5. Relationships: Called by `crates/agents/src/runner.rs`.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::time::Duration;

use bytes::Bytes;
use companion_engine::{DreadnoughtClient, normalize_root_url};
use futures::StreamExt;
use http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode};
use reqwest::header::AUTHORIZATION;
use rig_core::driver::{DynModel, Model};
use rig_core::http_client::{
    self, BoxedStream, HttpClientExt, LazyBody, MultipartForm, StreamingResponse,
};
use rig_core::operation::Completion;
use rig_core::providers::openai::wire::Auth;
use rig_core::providers::openai::{OpenAIConfig, Route};
use tokio_util::sync::CancellationToken;

use crate::error::AgentError;

/// Shared `HttpClientExt` adapter routing Rig requests through [`DreadnoughtClient`].
#[derive(Debug, Clone)]
pub struct DreadnoughtHttpTransport {
    client: DreadnoughtClient,
    cancel: CancellationToken,
}

impl DreadnoughtHttpTransport {
    /// Creates a new transport adapter bound to `client` and `cancel`.
    #[must_use]
    pub const fn new(client: DreadnoughtClient, cancel: CancellationToken) -> Self {
        Self { client, cancel }
    }

    #[allow(clippy::result_large_err)]
    async fn execute_request(&self, req: Request<Bytes>) -> http_client::Result<reqwest::Response> {
        if self.cancel.is_cancelled() {
            return Err(http_client::Error::permanent(AgentError::Cancelled));
        }

        let (parts, body) = req.into_parts();
        let cfg = self.client.config();
        let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
            .map_err(http_client::Error::permanent)?;
        let url = parts.uri.to_string();

        let mut builder = self
            .client
            .reqwest_client()
            .request(method, &url)
            .timeout(Duration::from_secs(cfg.request_timeout_secs.max(5)));

        let mut has_auth = false;
        for (name, val) in &parts.headers {
            if name.as_str().eq_ignore_ascii_case("authorization") {
                let empty_bearer = val
                    .to_str()
                    .ok()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("bearer"));
                if empty_bearer {
                    continue;
                }
                has_auth = true;
            }
            if let Ok(r_name) = reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes())
                && let Ok(r_val) = reqwest::header::HeaderValue::from_bytes(val.as_bytes())
            {
                builder = builder.header(r_name, r_val);
            }
        }
        if !has_auth && let Some(ref key) = cfg.api_key {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                builder = builder.header(AUTHORIZATION, format!("Bearer {trimmed}"));
            }
        }

        if !body.is_empty() {
            builder = builder.body(body);
        }

        let resp = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => {
                return Err(http_client::Error::permanent(AgentError::Cancelled));
            }
            sent = builder.send() => {
                sent.map_err(http_client::Error::transient)?
            }
        };
        Ok(resp)
    }
}

fn convert_status_and_headers(resp: &reqwest::Response) -> (StatusCode, HeaderMap) {
    let status =
        StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut headers = HeaderMap::new();
    for (name, val) in resp.headers() {
        if let Ok(h_name) = HeaderName::from_str(name.as_str())
            && let Ok(h_val) = HeaderValue::from_bytes(val.as_bytes())
        {
            headers.append(h_name, h_val);
        }
    }
    (status, headers)
}

#[allow(clippy::result_large_err)]
async fn read_bytes_cancellable(
    resp: reqwest::Response,
    cancel: &CancellationToken,
) -> http_client::Result<Bytes> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(http_client::Error::permanent(AgentError::Cancelled)),
        res = resp.bytes() => res.map_err(http_client::Error::transient),
    }
}

impl HttpClientExt for DreadnoughtHttpTransport {
    fn send(
        &self,
        req: Request<Bytes>,
    ) -> impl Future<Output = http_client::Result<Response<LazyBody>>> + Send + 'static {
        let this = self.clone();
        async move {
            let resp = this.execute_request(req).await?;
            let (status, headers) = convert_status_and_headers(&resp);
            if !status.is_success() {
                let bytes = read_bytes_cancellable(resp, &this.cancel).await?;
                let body_str = String::from_utf8_lossy(&bytes).into_owned();
                return Err(http_client::Error::non_success_with_details(
                    status, headers, body_str,
                ));
            }

            let cancel = this.cancel.clone();
            let lazy: LazyBody =
                Box::pin(async move { read_bytes_cancellable(resp, &cancel).await });
            let mut builder = Response::builder().status(status);
            if let Some(map) = builder.headers_mut() {
                *map = headers;
            }
            builder.body(lazy).map_err(http_client::Error::from)
        }
    }

    #[allow(clippy::manual_async_fn)]
    fn send_multipart(
        &self,
        _req: Request<MultipartForm>,
    ) -> impl Future<Output = http_client::Result<Response<LazyBody>>> + Send + 'static {
        async move {
            Err(http_client::Error::permanent(
                "multipart requests are not supported on Dreadnought transport",
            ))
        }
    }

    fn send_streaming(
        &self,
        req: Request<Bytes>,
    ) -> impl Future<Output = http_client::Result<StreamingResponse>> + Send {
        let this = self.clone();
        async move {
            let resp = this.execute_request(req).await?;
            let (status, headers) = convert_status_and_headers(&resp);
            if !status.is_success() {
                let bytes = read_bytes_cancellable(resp, &this.cancel).await?;
                let body_str = String::from_utf8_lossy(&bytes).into_owned();
                return Err(http_client::Error::non_success_with_details(
                    status, headers, body_str,
                ));
            }

            let cancel = this.cancel.clone();
            let stream: BoxedStream = Box::pin(futures::stream::unfold(
                Some((resp.bytes_stream(), cancel)),
                |state| async move {
                    let (mut byte_stream, cancel) = state?;
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Some((
                            Err(http_client::Error::permanent(AgentError::Cancelled)),
                            None,
                        )),
                        next = byte_stream.next() => match next {
                            Some(Ok(chunk)) => Some((Ok(chunk), Some((byte_stream, cancel)))),
                            Some(Err(err)) => Some((
                                Err(http_client::Error::transient(err)),
                                Some((byte_stream, cancel)),
                            )),
                            None => None,
                        }
                    }
                },
            ));
            let mut builder = Response::builder().status(status);
            if let Some(map) = builder.headers_mut() {
                *map = headers;
            }
            builder.body(stream).map_err(http_client::Error::from)
        }
    }
}

/// Resolves the target model identifier and builds an erased Rig [`DynModel<Completion>`].
pub async fn build_dreadnought_model(
    client: &DreadnoughtClient,
    model_override: Option<&str>,
    cancel: CancellationToken,
) -> Result<(DynModel<Completion>, String), AgentError> {
    let cfg = client.config();
    let explicit = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            cfg.model_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let model_id = if let Some(explicit) = explicit {
        explicit.to_owned()
    } else {
        let deadline =
            Duration::from_secs(cfg.connect_timeout_secs.max(1).saturating_mul(2).max(5));
        let models = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AgentError::Cancelled),
            timed = tokio::time::timeout(deadline, client.list_models()) => {
                match timed {
                    Ok(res) => res?,
                    Err(_) => return Err(AgentError::TimedOut(deadline.as_secs())),
                }
            }
        };
        models
            .into_iter()
            .map(|m| m.id.trim().to_owned())
            .find(|id| !id.is_empty())
            .unwrap_or_else(|| "default".to_owned())
    };

    let root = normalize_root_url(&cfg.base_url);
    let api_base = format!("{root}/v1");
    let api_key = cfg
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    let transport = DreadnoughtHttpTransport::new(client.clone(), cancel);
    let openai = OpenAIConfig::new(api_key)
        .with_auth(Auth::OptionalBearer)
        .with_base_url(api_base)
        .with_route(Route::Chat)
        .connect(transport);
    let completion: Model<_> = openai.completion(model_id.clone());
    Ok((completion.erase(), model_id))
}

#[allow(dead_code)]
fn _assert_pin_send_unused(_p: Pin<Box<dyn std::future::Future<Output = ()> + Send>>) {}
