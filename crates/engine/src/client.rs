//! HTTP/SSE client implementation for Dreadnought endpoints.
//!
//! 1. Responsibility: Executes `/health`, `/v1/models`, and `/v1/chat/completions` (sync & SSE streaming).
//! 2. Why it exists: Provides a single cancellation-aware async transport shared by all subsystems.
//! 3. Architectural boundaries: Service transport layer; uses `reqwest` on Tokio, never blocks UI thread.
//! 4. Dependencies: `reqwest`, `tokio`, `tokio-util`, `futures`, `serde_json`, `tracing`, `dreadnought-core`.
//! 5. Relationships: Wired into `crates/app` runtime and tested against the `axum` contract test server.

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use dreadnought_core::{EngineConfig, EngineHealthState};
use futures::StreamExt;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::EngineError;
use crate::reasoning_parser::{ParsedSegment, ReasoningStreamParser};
use crate::types::{ChatCompletion, ChatRequest, EngineHealthReport, ModelInfo, StreamEvent};

/// Shared, thread-safe HTTP/SSE client for Dreadnought.
#[derive(Debug, Clone)]
pub struct DreadnoughtClient {
    http: reqwest::Client,
    config: Arc<RwLock<EngineConfig>>,
}

impl DreadnoughtClient {
    /// Builds a new client from [`EngineConfig`].
    pub fn new(config: EngineConfig) -> Result<Self, EngineError> {
        let connect_timeout = Duration::from_secs(config.connect_timeout_secs.max(1));
        let http = reqwest::Client::builder()
            .connect_timeout(connect_timeout)
            .build()?;
        Ok(Self {
            http,
            config: Arc::new(RwLock::new(config)),
        })
    }

    /// Updates runtime connection settings without rebuilding the HTTP pool.
    pub fn update_config(&self, config: EngineConfig) {
        if let Ok(mut guard) = self.config.write() {
            *guard = config;
        }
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
        let url = format!("{}/health", normalize_root(&cfg.base_url));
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
        let url = format!("{}/v1/models", normalize_root(&cfg.base_url));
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
        let url = format!("{}/v1/chat/completions", normalize_root(&cfg.base_url));
        let payload = build_chat_body(&req, &cfg, false);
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

        if let Some(rc) = msg.get("reasoning_content").and_then(Value::as_str) {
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
        let cfg = self.config();
        let url = format!("{}/v1/chat/completions", normalize_root(&cfg.base_url));
        let payload = build_chat_body(&req, &cfg, true);

        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(EngineError::Cancelled),
            res = self
                .http
                .post(&url)
                .headers(auth_headers(cfg.api_key.as_deref())?)
                .json(&payload)
                .send() => res?,
        };

        if !resp.status().is_success() {
            return Err(parse_http_error(resp).await);
        }

        let (tx, rx) = mpsc::channel(128);
        let idle_secs = cfg.stream_idle_timeout_secs.max(5);
        tokio::spawn(async move {
            drive_sse_stream(resp, idle_secs, cancel, tx).await;
        });
        Ok(rx)
    }
}

async fn drive_sse_stream(
    resp: reqwest::Response,
    idle_secs: u64,
    cancel: CancellationToken,
    tx: mpsc::Sender<Result<StreamEvent, EngineError>>,
) {
    let mut byte_stream = resp.bytes_stream();
    let mut parser = ReasoningStreamParser::new();
    let mut sse_buf = String::new();
    let mut finish_reason: Option<String> = None;

    loop {
        let next_chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                drop(byte_stream);
                flush_parser(&mut parser, &tx).await;
                let _ = tx.send(Ok(StreamEvent::Cancelled)).await;
                return;
            }
            step = tokio::time::timeout(Duration::from_secs(idle_secs), byte_stream.next()) => {
                match step {
                    Ok(chunk) => chunk,
                    Err(_) => {
                        let _ = tx.send(Err(EngineError::StreamIdleTimeout(idle_secs))).await;
                        return;
                    }
                }
            }
        };

        let Some(chunk_res) = next_chunk else {
            break;
        };
        let bytes = match chunk_res {
            Ok(b) => b,
            Err(err) => {
                let _ = tx.send(Err(EngineError::Network(err))).await;
                return;
            }
        };

        sse_buf.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(newline_pos) = sse_buf.find('\n') {
            let line = sse_buf[..newline_pos].trim_end_matches('\r').to_owned();
            sse_buf.drain(..=newline_pos);
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                flush_parser(&mut parser, &tx).await;
                let _ = tx
                    .send(Ok(StreamEvent::Finished {
                        finish_reason: finish_reason.take(),
                    }))
                    .await;
                return;
            }
            if let Err(err) = handle_sse_json(data, &mut parser, &mut finish_reason, &tx).await {
                let _ = tx.send(Err(err)).await;
                return;
            }
        }
    }

    flush_parser(&mut parser, &tx).await;
    let _ = tx.send(Ok(StreamEvent::Finished { finish_reason })).await;
}

async fn handle_sse_json(
    data: &str,
    parser: &mut ReasoningStreamParser,
    finish_reason: &mut Option<String>,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> Result<(), EngineError> {
    let val: Value =
        serde_json::from_str(data).map_err(|e| EngineError::Parse(format!("{e}: {data}")))?;
    if let Some(err_obj) = val.get("error") {
        let msg = err_obj
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown stream error")
            .to_owned();
        return Err(EngineError::ServerError {
            status: 500,
            message: msg,
        });
    }

    if let Some(usage) = val.get("usage").filter(|u| !u.is_null()) {
        let prompt_tokens = usage
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let completion_tokens = usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let _ = tx
            .send(Ok(StreamEvent::Usage {
                prompt_tokens,
                completion_tokens,
            }))
            .await;
    }

    let Some(choice) = val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    else {
        return Ok(());
    };

    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        *finish_reason = Some(reason.to_owned());
    }

    if let Some(delta) = choice.get("delta") {
        if let Some(rc) = delta
            .get("reasoning_content")
            .or_else(|| delta.get("thinking"))
            .and_then(Value::as_str)
            && let Some(ParsedSegment::Reasoning(text)) = parser.push_reasoning_field(rc)
        {
            let _ = tx.send(Ok(StreamEvent::ReasoningDelta(text))).await;
        }
        if let Some(content) = delta.get("content").and_then(Value::as_str) {
            for seg in parser.push_content(content) {
                emit_segment(seg, tx).await;
            }
        }
    }
    Ok(())
}

async fn flush_parser(
    parser: &mut ReasoningStreamParser,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) {
    for seg in parser.finish() {
        emit_segment(seg, tx).await;
    }
}

async fn emit_segment(seg: ParsedSegment, tx: &mpsc::Sender<Result<StreamEvent, EngineError>>) {
    let ev = match seg {
        ParsedSegment::Content(s) => StreamEvent::ContentDelta(s),
        ParsedSegment::Reasoning(s) => StreamEvent::ReasoningDelta(s),
    };
    let _ = tx.send(Ok(ev)).await;
}

fn normalize_root(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    trimmed.strip_suffix("/v1").unwrap_or(trimmed).to_owned()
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

fn build_chat_body(req: &ChatRequest, cfg: &EngineConfig, stream: bool) -> Value {
    let mut body = json!({
        "messages": req.messages,
        "stream": stream,
    });
    if let Some(model) = req.model.as_deref().or(cfg.model_id.as_deref()) {
        body["model"] = json!(model);
    }
    if let Some(max_tok) = req.max_completion_tokens {
        body["max_completion_tokens"] = json!(max_tok);
    }
    if let Some(temp) = req.temperature {
        body["temperature"] = json!(temp);
    }
    if let Some(top_p) = req.top_p {
        body["top_p"] = json!(top_p);
    }
    if let Some(seed) = req.seed {
        body["seed"] = json!(seed);
    }
    if !req.stop.is_empty() {
        body["stop"] = json!(req.stop);
    }
    if let Some(rf) = &req.response_format {
        body["response_format"] = rf.clone();
    }
    body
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
