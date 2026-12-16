//! Typed errors for the Signals lifecycle, anti-fatigue, and persistence engine.
//!
//! 1. Responsibility: Defines `SignalError` covering invalid state transitions, rate limits, and SQLite errors.
//! 2. Why it exists: Prevents silent state corruption across UI, heartbeat, and Rig tool transitions.
//! 3. Architectural boundaries: Service crate error enum; zero UI or HTTP dependencies.
//! 4. Dependencies: `thiserror`, `companion-{core,storage}`.
//! 5. Relationships: Returned by `lifecycle`, `engine`, `crates/app`, and Signal Rig tools.

use companion_core::SignalId;
use companion_storage::StorageError;
use thiserror::Error;

/// Failure returned by Signal lifecycle and scheduling operations.
#[derive(Debug, Error)]
pub enum SignalError {
    /// Requested state machine transition is disallowed from the current state (§4.14B).
    #[error("invalid signal transition from `{from}` via `{action}`")]
    InvalidTransition {
        /// Current lifecycle state kind.
        from: &'static str,
        /// Attempted transition action.
        action: &'static str,
    },

    /// Target signal ID does not exist in SQLite.
    #[error("signal `{0}` not found")]
    NotFound(SignalId),

    /// Rig custom signal rate limit exceeded.
    #[error("custom signal creation rate limit exceeded ({0})")]
    RateLimited(String),

    /// Validation error on user/agent inputs (e.g., empty title).
    #[error("invalid signal input: {0}")]
    InvalidInput(String),

    /// SQLite repository error.
    #[error("signal storage error: {0}")]
    Storage(#[from] StorageError),
}
