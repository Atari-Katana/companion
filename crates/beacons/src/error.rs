//! Typed errors for the Attention Beacons lifecycle, anti-fatigue, and persistence engine.
//!
//! 1. Responsibility: Defines `BeaconError` covering invalid state transitions, rate limits, and SQLite errors.
//! 2. Why it exists: Prevents silent state corruption across UI, heartbeat, and Rig tool transitions.
//! 3. Architectural boundaries: Service crate error enum; zero UI or HTTP dependencies.
//! 4. Dependencies: `thiserror`, `dreadnought-{core,storage}`.
//! 5. Relationships: Returned by `lifecycle`, `engine`, `crates/app`, and Beacon Rig tools.

use dreadnought_core::BeaconId;
use dreadnought_storage::StorageError;
use thiserror::Error;

/// Failure returned by Attention Beacon lifecycle and scheduling operations.
#[derive(Debug, Error)]
pub enum BeaconError {
    /// Requested state machine transition is disallowed from the current state (§4.14B).
    #[error("invalid beacon transition from `{from}` via `{action}`")]
    InvalidTransition {
        /// Current lifecycle state kind.
        from: &'static str,
        /// Attempted transition action.
        action: &'static str,
    },

    /// Target beacon ID does not exist in SQLite.
    #[error("attention beacon `{0}` not found")]
    NotFound(BeaconId),

    /// Rig custom beacon rate limit exceeded.
    #[error("custom beacon creation rate limit exceeded ({0})")]
    RateLimited(String),

    /// Validation error on user/agent inputs (e.g., empty title).
    #[error("invalid beacon input: {0}")]
    InvalidInput(String),

    /// SQLite repository error.
    #[error("beacon storage error: {0}")]
    Storage(#[from] StorageError),
}
