//! Typed errors for the Chain of Verification pipeline.
//!
//! 1. Responsibility: Defines `VerifyError` for cancellation, transport failures, and budget errors.
//! 2. Why it exists: Keeps CoV failures explicit and never leaks partial drafts as successes.
//! 3. Architectural boundaries: Library error module.
//! 4. Dependencies: `thiserror`, `dreadnought-{engine,memory}`.
//! 5. Relationships: Returned by `VerificationPipeline::verify_turn`.

use thiserror::Error;

/// Errors returned while running the 7-step Chain of Verification pipeline.
#[derive(Debug, Error)]
pub enum VerifyError {
    /// Turn or verification was cancelled by user or persona switch.
    #[error("chain of verification cancelled")]
    Cancelled,

    /// Dreadnought inference transport failed during a CoV step.
    #[error("Dreadnought engine failure during {step}: {details}")]
    EngineStep {
        /// CoV step name.
        step: &'static str,
        /// Exact upstream error detail.
        details: String,
    },

    /// Evidence recall failed inside Engram.
    #[error("memory recall failed during CoV evidence gathering: {0}")]
    Memory(#[from] dreadnought_memory::MemoryServiceError),
}
