#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Shared HTTP/SSE transport client for the Dreadnought inference engine.
//!
//! 1. Responsibility: Manages Dreadnought health checks, model discovery, chat completions, streaming, and cancellation.
//! 2. Why it exists: Centralizes wire protocol handling, auth, timeouts, and reasoning-token separation.
//! 3. Architectural boundaries: Service/Transport layer; depends on `companion-core`, `reqwest`, and `tokio`.
//! 4. Dependencies: `reqwest`, `tokio`, `tokio-util`, `futures`, `serde_json`, `thiserror`, `tracing`.
//! 5. Relationships: Shared by `crates/app`, `crates/ui` (via `app` bridge), and future `agents`/`verify`/`memory`.

pub mod client;
pub mod error;
pub mod reasoning_parser;
mod sse;
mod sse_wire;
pub mod timing;
pub mod types;

pub use client::{DreadnoughtClient, default_chat_stop_sequences, normalize_root_url};
pub use error::EngineError;
pub use reasoning_parser::{ParsedSegment, ReasoningStreamParser};
pub use timing::{StreamTimingSink, StreamTimingSnapshot};
pub use types::{
    ChatCompletion, ChatPromptMessage, ChatRequest, EngineHealthReport, ModelInfo, StreamEvent,
};
