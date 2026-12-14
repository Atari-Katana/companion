//! Typed errors for the Rig agent runtime, transport bridge, and tool guards.
//!
//! 1. Responsibility: Defines `AgentError` preserving exact causes across Rig, transport, and storage.
//! 2. Why it exists: Enforces zero swallowed errors during bounded multi-turn tool execution.
//! 3. Architectural boundaries: Service crate error enum; depends on `rig-agent`, `dreadnought-{engine,storage}`.
//! 4. Dependencies: `thiserror`, `rig-agent`, `dreadnought-engine`, `dreadnought-storage`.
//! 5. Relationships: Returned by `AgentExecutionService` and surfaced directly in chat error cards.

use thiserror::Error;

/// Failure returned by bounded Rig agent orchestration.
#[derive(Debug, Error)]
pub enum AgentError {
    /// Underlying Rig multi-turn prompt or completion execution error.
    #[error("agent prompt failed: {0}")]
    Prompt(#[from] Box<rig_agent::completion::PromptError>),

    /// Transport or model discovery error from [`dreadnought_engine::DreadnoughtClient`].
    #[error("dreadnought transport failed: {0}")]
    Engine(#[from] dreadnought_engine::EngineError),

    /// SQLite persistence failure while recording tool provenance.
    #[error("tool persistence failed: {0}")]
    Storage(#[from] dreadnought_storage::StorageError),

    /// Agent configuration failed validation (e.g., zero turn budget).
    #[error("invalid agent configuration: {0}")]
    InvalidConfig(String),

    /// Execution was explicitly cancelled by the user or persona switch.
    #[error("agent run cancelled")]
    Cancelled,

    /// Agent exceeded its configured wall-clock timeout.
    #[error("agent run timed out after {0}s")]
    TimedOut(u64),
}
