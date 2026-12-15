//! Wire DTOs and streaming event types for Dreadnought OpenAI-compatible routes.
//!
//! 1. Responsibility: Defines `ChatRequest`, `ChatCompletion`, `ModelInfo`, `EngineHealthReport`, and `StreamEvent`.
//! 2. Why it exists: Gives callers a typed contract insulated from raw JSON payloads.
//! 3. Architectural boundaries: Transport layer types; references only `companion-core` health enum.
//! 4. Dependencies: `serde`, `companion-core`.
//! 5. Relationships: Produced and consumed by `DreadnoughtClient`.

use companion_core::EngineHealthState;
use serde::{Deserialize, Serialize};

/// Single message sent in a `/v1/chat/completions` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPromptMessage {
    /// Role (`"system"`, `"user"`, `"assistant"`, or `"tool"`).
    pub role: String,
    /// Text content of the message.
    pub content: String,
}

/// Request payload for `DreadnoughtClient::chat_complete` and `chat_stream`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Target model identifier (optional if Dreadnought routes to loaded model).
    pub model: Option<String>,
    /// Ordered conversation history.
    pub messages: Vec<ChatPromptMessage>,
    /// Optional completion token cap.
    pub max_completion_tokens: Option<u32>,
    /// Optional sampling temperature.
    pub temperature: Option<f32>,
    /// Optional nucleus sampling `top_p`.
    pub top_p: Option<f32>,
    /// Optional presence penalty (`-2.0..=2.0`) discouraging token repetition.
    pub presence_penalty: Option<f32>,
    /// Optional frequency penalty (`-2.0..=2.0`) penalizing high-frequency repeats.
    pub frequency_penalty: Option<f32>,
    /// Optional seed for deterministic sampling.
    pub seed: Option<u64>,
    /// Optional stop sequences.
    pub stop: Vec<String>,
    /// Optional structured JSON response format (`{"type":"json_object"}`).
    pub response_format: Option<serde_json::Value>,
}

impl ChatRequest {
    /// Constructs a default request for `messages`.
    #[must_use]
    pub fn new(messages: Vec<ChatPromptMessage>) -> Self {
        Self {
            model: None,
            messages,
            max_completion_tokens: None,
            temperature: None,
            top_p: None,
            presence_penalty: None,
            frequency_penalty: None,
            seed: None,
            stop: Vec::new(),
            response_format: None,
        }
    }
}

/// Completed non-streaming response from `/v1/chat/completions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatCompletion {
    /// Response completion ID.
    pub id: String,
    /// Model identifier reported by Dreadnought.
    pub model: String,
    /// Final visible assistant text (reasoning stripped).
    pub content: String,
    /// Extracted reasoning trace, if present.
    pub reasoning_content: Option<String>,
    /// OpenAI `finish_reason` (`"stop"`, `"length"`, `"tool_calls"`).
    pub finish_reason: Option<String>,
    /// Prompt tokens reported in `usage`.
    pub prompt_tokens: u32,
    /// Completion tokens reported in `usage`.
    pub completion_tokens: u32,
}

/// Model metadata returned by `GET /v1/models`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model identifier.
    pub id: String,
    /// Maximum context window length if advertised.
    pub max_model_len: Option<u32>,
    /// Architecture string if advertised.
    pub architecture: Option<String>,
}

/// Health probe snapshot returned by `GET /health`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineHealthReport {
    /// Normalized health state.
    pub state: EngineHealthState,
    /// Round-trip latency in milliseconds if reachable.
    pub latency_ms: Option<u64>,
    /// Diagnostic error summary when unhealthy or unreachable.
    pub error_summary: Option<String>,
}

/// Incremental event yielded by `DreadnoughtClient::chat_stream`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// Visible final assistant text delta.
    ContentDelta(String),
    /// Internal reasoning / `<think>` text delta (never merged into content).
    ReasoningDelta(String),
    /// Token usage telemetry emitted near stream end.
    Usage {
        /// Prompt tokens processed.
        prompt_tokens: u32,
        /// Completion tokens generated.
        completion_tokens: u32,
    },
    /// Stream reached completion (`[DONE]` or `finish_reason`).
    Finished {
        /// Finish reason reported by Dreadnought.
        finish_reason: Option<String>,
    },
    /// Stream aborted cleanly due to local cancellation.
    Cancelled,
}
