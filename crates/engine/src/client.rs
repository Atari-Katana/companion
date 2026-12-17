//! HTTP/SSE client implementation for Dreadnought endpoints.
//!
//! 1. Responsibility: Executes `/health`, `/v1/models`, and `/v1/chat/completions` (sync & SSE streaming).
//! 2. Why it exists: Provides a single cancellation-aware async transport shared by all subsystems.
//! 3. Architectural boundaries: Service transport layer; uses `reqwest` on Tokio, never blocks UI thread.
//! 4. Dependencies: `reqwest`, `tokio`, `tokio-util`, `futures`, `serde_json`, `tracing`, `companion-core`.
//! 5. Relationships: Wired into `crates/app` runtime and tested against the `axum` contract test server.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use companion_core::{EngineConfig, EngineHealthState};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::EngineError;
use crate::reasoning_parser::{ParsedSegment, ReasoningStreamParser};
use crate::sse::drive_sse_stream;
use crate::timing::StreamTimingSink;
use crate::types::{
    ChatCompletion, ChatPromptMessage, ChatRequest, EngineHealthReport, ModelInfo, StreamEvent,
};

/// Shared, thread-safe HTTP/SSE client for Dreadnought.
#[derive(Debug, Clone)]
pub struct DreadnoughtClient {
    http: reqwest::Client,
    config: Arc<RwLock<EngineConfig>>,
    warm_pool: Arc<AtomicBool>,
}

impl DreadnoughtClient {
    /// Builds a new client from [`EngineConfig`].
    pub fn new(config: EngineConfig) -> Result<Self, EngineError> {
        let connect_timeout = Duration::from_secs(config.connect_timeout_secs.max(1));
        let eng_cfg = companion_core::tuning::current_tuning().engine.clone();
        let max_idle = usize::try_from(eng_cfg.http_pool_max_idle_per_host).unwrap_or(8);
        let http = reqwest::Client::builder()
            .connect_timeout(connect_timeout)
            .tcp_nodelay(true)
            .pool_max_idle_per_host(max_idle)
            .pool_idle_timeout(Duration::from_secs(eng_cfg.http_pool_idle_timeout_secs))
            .build()?;
        Ok(Self {
            http,
            config: Arc::new(RwLock::new(config)),
            warm_pool: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Updates runtime connection settings without rebuilding the HTTP pool.
    pub fn update_config(&self, config: EngineConfig) {
        if let Ok(mut guard) = self.config.write() {
            *guard = config;
        }
        self.warm_pool.store(false, Ordering::Release);
    }

    /// Returns a snapshot of the current [`EngineConfig`].
    #[must_use]
    pub fn config(&self) -> EngineConfig {
        self.config.read().map(|g| g.clone()).unwrap_or_default()
    }

    /// Exposes the underlying shared `reqwest::Client` connection pool for adapters (e.g., Rig).
    #[must_use]
    pub const fn reqwest_client(&self) -> &reqwest::Client {
        &self.http
    }

    /// Probes `GET /health` and reports reachability and latency.
    pub async fn health(&self) -> EngineHealthReport {
        let cfg = self.config();
        let url = format!("{}/health", normalize_root_url(&cfg.base_url));
        let start = Instant::now();
        let res = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(cfg.connect_timeout_secs.max(1)))
            .send()
            .await;

        let latency_ms = Some(u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX));
        match res {
            Ok(resp) if resp.status().is_success() => {
                let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                if body.get("status").and_then(Value::as_str) == Some("ok") {
                    EngineHealthReport {
                        state: EngineHealthState::Healthy,
                        latency_ms,
                        error_summary: None,
                    }
                } else {
                    EngineHealthReport {
                        state: EngineHealthState::Unavailable,
                        latency_ms,
                        error_summary: Some(format!("unexpected /health payload: {body}")),
                    }
                }
            }
            Ok(resp) => EngineHealthReport {
                state: EngineHealthState::Unavailable,
                latency_ms,
                error_summary: Some(format!("HTTP {}", resp.status().as_u16())),
            },
            Err(err) => EngineHealthReport {
                state: EngineHealthState::Unreachable,
                latency_ms: None,
                error_summary: Some(err.to_string()),
            },
        }
    }

    /// Fetches available served models via `GET /v1/models`.
    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, EngineError> {
        let cfg = self.config();
        let url = format!("{}/v1/models", normalize_root_url(&cfg.base_url));
        let resp = self
            .http
            .get(&url)
            .headers(auth_headers(cfg.api_key.as_deref())?)
            .timeout(Duration::from_secs(cfg.connect_timeout_secs.max(1)))
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(parse_http_error(resp).await);
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| EngineError::Parse(e.to_string()))?;
        let data = body
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| EngineError::Parse("missing 'data' array in /v1/models".to_owned()))?;
        data.iter()
            .map(|item| {
                serde_json::from_value::<ModelInfo>(item.clone())
                    .map_err(|e| EngineError::Parse(e.to_string()))
            })
            .collect()
    }

    /// Executes a non-streaming `POST /v1/chat/completions` request.
    pub async fn chat_complete(&self, req: ChatRequest) -> Result<ChatCompletion, EngineError> {
        let cfg = self.config();
        let url = format!("{}/v1/chat/completions", normalize_root_url(&cfg.base_url));
        let payload = build_wire_chat_body(&req, &cfg, false);
        let resp = self
            .http
            .post(&url)
            .headers(auth_headers(cfg.api_key.as_deref())?)
            .timeout(Duration::from_secs(cfg.request_timeout_secs.max(5)))
            .json(&payload)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(parse_http_error(resp).await);
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| EngineError::Parse(e.to_string()))?;

        let choice = body
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| EngineError::Parse("missing choices[0]".to_owned()))?;
        let msg = choice.get("message").unwrap_or(&Value::Null);
        let raw_content = msg.get("content").and_then(Value::as_str).unwrap_or("");
        let mut parser = ReasoningStreamParser::new();
        let mut content = String::new();
        let mut reasoning = String::new();

        if let Some(rc) = msg
            .get("reasoning_content")
            .or_else(|| msg.get("thinking"))
            .and_then(Value::as_str)
        {
            reasoning.push_str(rc);
        }
        for seg in parser
            .push_content(raw_content)
            .into_iter()
            .chain(parser.finish())
        {
            match seg {
                ParsedSegment::Content(s) => content.push_str(&s),
                ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
            }
        }

        let usage = body.get("usage").unwrap_or(&Value::Null);
        Ok(ChatCompletion {
            id: body
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            model: body
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            content,
            reasoning_content: (!reasoning.is_empty()).then_some(reasoning),
            finish_reason: choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
            prompt_tokens: usage
                .get("prompt_tokens")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            completion_tokens: usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
        })
    }

    /// Starts a streaming `POST /v1/chat/completions` SSE session bounded by `cancel`.
    pub async fn chat_stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<mpsc::Receiver<Result<StreamEvent, EngineError>>, EngineError> {
        self.chat_stream_with_timing(req, cancel, None).await
    }

    /// Starts a streaming `POST /v1/chat/completions` SSE session while capturing transport and SSE timings.
    pub async fn chat_stream_with_timing(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
        timing: Option<Arc<StreamTimingSink>>,
    ) -> Result<mpsc::Receiver<Result<StreamEvent, EngineError>>, EngineError> {
        let cfg = self.config();
        let url = format!("{}/v1/chat/completions", normalize_root_url(&cfg.base_url));
        let ser_start = Instant::now();
        let payload = build_wire_chat_body(&req, &cfg, true);
        let body_bytes =
            serde_json::to_vec(&payload).map_err(|e| EngineError::InvalidRequest(e.to_string()))?;
        let ser_end = Instant::now();
        if let Some(ref sink) = timing {
            sink.record_serialization(ser_start, ser_end);
        }

        let reused_hint = self.warm_pool.load(Ordering::Acquire);
        let disp_start = Instant::now();
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(EngineError::Cancelled),
            res = self
                .http
                .post(&url)
                .headers(auth_headers(cfg.api_key.as_deref())?)
                .timeout(Duration::from_secs(cfg.request_timeout_secs.max(5)))
                .body(body_bytes)
                .send() => res?,
        };
        let hdr_recv = Instant::now();
        self.warm_pool.store(true, Ordering::Release);
        if let Some(ref sink) = timing {
            sink.record_dispatch(disp_start, hdr_recv, reused_hint);
        }

        if !resp.status().is_success() {
            let err = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(EngineError::Cancelled),
                err = parse_http_error(resp) => err,
            };
            return Err(err);
        }

        let cap = usize::try_from(
            companion_core::tuning::current_tuning()
                .engine
                .sse_channel_capacity,
        )
        .unwrap_or(1024)
        .clamp(16, 1024);
        let (tx, rx) = mpsc::channel(cap);
        let idle_secs = cfg.stream_idle_timeout_secs.max(5);
        tokio::spawn(async move {
            drive_sse_stream(resp, idle_secs, cancel, tx, timing).await;
        });
        Ok(rx)
    }

    /// Counts exact input tokens via `POST /v1/responses/input_tokens`.
    pub async fn count_input_tokens(
        &self,
        messages: &[ChatPromptMessage],
    ) -> Result<usize, EngineError> {
        let cfg = self.config();
        let url = format!(
            "{}/v1/responses/input_tokens",
            normalize_root_url(&cfg.base_url)
        );
        let resp = self
            .http
            .post(&url)
            .headers(auth_headers(cfg.api_key.as_deref())?)
            .timeout(Duration::from_secs(cfg.connect_timeout_secs.clamp(1, 5)))
            .json(&json!({ "input": messages }))
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(parse_http_error(resp).await);
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| EngineError::Parse(e.to_string()))?;
        body.get("input_tokens")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| {
                EngineError::Parse(
                    "missing 'input_tokens' in /v1/responses/input_tokens".to_owned(),
                )
            })
    }
}

/// Returns canonical ChatML stop sequences preventing turn-boundary bleed on Dreadnought models.
#[must_use]
pub fn default_chat_stop_sequences() -> Vec<String> {
    vec![
        "<|im_end|>".to_owned(),
        "<|endoftext|>".to_owned(),
        "<|im_start|>".to_owned(),
    ]
}

/// Strips trailing slashes and any repeated `/v1` path suffixes from a Dreadnought base URL.
#[must_use]
pub fn normalize_root_url(raw: &str) -> String {
    let mut cur = raw.trim();
    loop {
        let no_slash = cur.trim_end_matches('/');
        if let Some(stripped) = no_slash.strip_suffix("/v1") {
            cur = stripped;
        } else {
            return no_slash.to_owned();
        }
    }
}

fn auth_headers(api_key: Option<&str>) -> Result<HeaderMap, EngineError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        let val = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|e| EngineError::InvalidRequest(format!("invalid api_key header: {e}")))?;
        headers.insert(AUTHORIZATION, val);
    }
    Ok(headers)
}

#[derive(Serialize)]
struct WireChatBody<'a> {
    messages: &'a [ChatPromptMessage],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frequency_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    stop: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<&'a Value>,
}

fn slice_is_empty(s: &[String]) -> bool {
    s.is_empty()
}

fn build_wire_chat_body<'a>(
    req: &'a ChatRequest,
    cfg: &'a EngineConfig,
    stream: bool,
) -> WireChatBody<'a> {
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or_else(|| {
            cfg.model_id
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
        });
    WireChatBody {
        messages: &req.messages,
        stream,
        model,
        max_completion_tokens: req.max_completion_tokens,
        temperature: req.temperature,
        top_p: req.top_p,
        presence_penalty: req.presence_penalty,
        frequency_penalty: req.frequency_penalty,
        seed: req.seed,
        stop: &req.stop,
        response_format: req.response_format.as_ref(),
    }
}

async fn parse_http_error(resp: reqwest::Response) -> EngineError {
    let status = resp.status().as_u16();
    let body_text = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
    let err_obj = parsed.get("error").unwrap_or(&parsed);
    let msg = err_obj
        .get("message")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(if body_text.is_empty() {
            "HTTP error"
        } else {
            &body_text
        })
        .to_owned();
    let code = err_obj
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    match status {
        401 => EngineError::Unauthorized(msg),
        400 => EngineError::InvalidRequest(msg),
        404 => EngineError::NotFound(msg),
        413 => EngineError::PayloadTooLarge(msg),
        426 | 501 => EngineError::NotSupported { code, message: msg },
        503 => EngineError::Unavailable(msg),
        _ => EngineError::ServerError {
            status,
            message: msg,
        },
    }
}
