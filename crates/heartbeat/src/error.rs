//! Error types for heartbeat subscriber execution.
//!
//! 1. Responsibility: Defines `SubscriberError` returned by `HeartbeatSubscriber::on_tick`.
//! 2. Why it exists: Isolates subscriber failures cleanly for diagnostics and telemetry.
//! 3. Architectural boundaries: Service error module.
//! 4. Dependencies: `thiserror`.
//! 5. Relationships: Returned by `HeartbeatSubscriber::on_tick` and recorded in `SubscriberStats`.

use thiserror::Error;

/// Typed error returned by a heartbeat subscriber tick.
#[derive(Debug, Error)]
pub enum SubscriberError {
    /// Subscriber failed to complete its tick work.
    #[error("subscriber failed: {0}")]
    Failed(String),
}
