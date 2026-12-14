//! Typed error definitions for Dreadnought HTTP and SSE transport.
//!
//! 1. Responsibility: Maps Dreadnought HTTP error envelopes, network failures, and timeouts to `EngineError`.
//! 2. Why it exists: Prevents swallowing server errors or converting failures into apparent success.
//! 3. Architectural boundaries: Transport error module; no UI dependencies.
//! 4. Dependencies: `thiserror`, `reqwest`, `serde_json`.
//! 5. Relationships: Returned by `DreadnoughtClient` methods and emitted through `StreamEvent` receivers.

use thiserror::Error;

/// Typed errors emitted by the Dreadnought transport client.
#[derive(Debug, Error)]
pub enum EngineError {
    /// Missing or invalid API key (`401`).
    #[error("authentication failed: {0}")]
    Unauthorized(String),

    /// Malformed request or invalid model parameter (`400`).
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    /// Requested endpoint or model was not found (`404`).
    #[error("not found: {0}")]
    NotFound(String),

    /// Server does not support requested operation (`426` / `501`).
    #[error("not supported ({code}): {message}")]
    NotSupported {
        /// Machine-readable error code.
        code: String,
        /// Human-readable details.
        message: String,
    },

    /// Request body exceeded Dreadnought `max_request_bytes` (`413`).
    #[error("request too large: {0}")]
    PayloadTooLarge(String),

    /// Engine is temporarily unavailable or all slots busy (`503`).
    #[error("engine unavailable: {0}")]
    Unavailable(String),

    /// Server returned an unexpected HTTP status code or SSE error payload.
    #[error("server error ({status}): {message}")]
    ServerError {
        /// HTTP status code (or 500 for mid-stream SSE errors).
        status: u16,
        /// Error message from Dreadnought.
        message: String,
    },

    /// Underlying HTTP client / network transport failure.
    #[error("network transport error: {0}")]
    Network(#[from] reqwest::Error),

    /// Failed to parse JSON or SSE frame.
    #[error("stream or JSON parse error: {0}")]
    Parse(String),

    /// SSE stream went silent longer than `stream_idle_timeout_secs`.
    #[error("stream idle timeout after {0}s")]
    StreamIdleTimeout(u64),

    /// Request was explicitly cancelled via `CancellationToken`.
    #[error("generation cancelled")]
    Cancelled,
}
