# Design Spec: `crates/engine`

## 1. Responsibilities & Boundaries
- Single shared HTTP/SSE transport gateway to Dreadnought (`inference-serve` / `inference-launcher`).
- Implements streaming chat completions, mid-stream cancellation, health/slots probing, reasoning/content separation, `rig_core::Model` wire adapter, and `engram::LlmClient` adapter.
- Never depends on `gpui`, `sqlx`, or domain UI crates.

## 2. Public Interface

```rust
pub struct DreadnoughtClient {
    http: reqwest::Client,
    config: Arc<RwLock<EngineConfig>>,
}

pub enum StreamEvent {
    ContentDelta(String),
    ReasoningDelta(String),
    ToolCall(ParsedToolCall),
    Usage { prompt_tokens: u32, completion_tokens: u32 },
    Finished { finish_reason: String },
    Cancelled,
}
```

### Core Methods
- `health(&self) -> Result<EngineHealthStatus, EngineError>`: `GET /health` + latency measurement; distinguishes `Ok`, `Unavailable` (503), and `Unreachable`.
- `list_models(&self) -> Result<Vec<ModelInfo>, EngineError>`: `GET /v1/models`.
- `chat_complete(&self, req: ChatRequest) -> Result<ChatCompletion, EngineError>`: non-streaming `POST /v1/chat/completions` (used by CoV, extraction, summarization).
- `chat_stream(&self, req: ChatRequest, cancel: CancellationToken) -> Result<mpsc::Receiver<Result<StreamEvent, EngineError>>, EngineError>`: streaming `POST /v1/chat/completions` over `reqwest` byte stream + SSE line framer + reasoning tag parser.
- `rig_completion_model(&self, model_id: &str) -> Result<rig_core::DynModel<rig_core::completion::Completion>, EngineError>`: binds Rig's OpenAI chat-completions wire (`rig_core::providers::openai::OpenAIConfig`) to the shared base URL, API key, and `reqwest::Client`.
- `as_engram_llm(&self, model_id: String) -> Arc<dyn engram::LlmClient>`: implements `complete()` and `structured_output()` (passing `response_format: { "type": "json_object" }`) over `chat_complete()`.

## 3. Streaming Reasoning Parser (`reasoning_parser.rs`)

Because Dreadnought (`prompt_bridge.rs:122`) sets `"enable_thinking": false` and emits `delta.content` only (ADR-007), while Qwen templates or future server updates may emit either `<think>...</think>` or `delta.reasoning_content`:

1. If SSE JSON `choices[0].delta.reasoning_content` (or `delta.thinking`) is present and non-empty, emit `StreamEvent::ReasoningDelta` directly.
2. Any text in `choices[0].delta.content` feeds an incremental finite-state scanner:
   - `State::Content` -> scans for `<think>`; holds trailing suffix if it matches a strict prefix of `"<think>"` (up to 6 bytes). Everything before `<think>` emits as `ContentDelta`.
   - `State::Thinking` -> scans for `</think>`; holds trailing suffix if it matches a strict prefix of `"</think>"` (up to 7 bytes). Everything inside emits as `ReasoningDelta`.
3. On stream `[DONE]` or `CancellationToken::cancelled()`: flush any buffered non-tag prefix cleanly to its current channel (`ContentDelta` or `ReasoningDelta`) without dropping characters.

## 4. Cancellation & Connection-Loss Handling

- Each active streaming turn receives a child `CancellationToken`.
- Cancelling drops the underlying `reqwest` SSE byte stream immediately and sends `StreamEvent::Cancelled`, allowing `crates/ui` and `crates/storage` to persist partial `content` + `reasoning_content` with `MessageStatus::Cancelled`.
- Request timeouts differentiate `connect_timeout` (fast failure -> `EngineHealth` signal) vs `stream_idle_timeout` (configurable, accommodating tool-buffered requests per `openai_chat.rs`).
- Auth headers: injects `Authorization: Bearer <key>` when `api_key` is non-empty, matching `auth_cors.rs`.

## 5. Contract Test Server (`tests/contract_server/`)

- Implemented using `axum` exclusively inside `tests/` (never compiled into production binaries).
- Faithfully mirrors Dreadnought's routes (`/health`, `/v1/models`, `/v1/chat/completions` sync + SSE + tool calls + `<think>` blocks + auth enforcement + error envelopes) to enable deterministic E2E, cancellation, Rig tool-loop, and CoV integration tests offline.
