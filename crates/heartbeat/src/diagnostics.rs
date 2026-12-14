//! Live diagnostics snapshots for the centralized heartbeat scheduler.
//!
//! 1. Responsibility: Holds `HeartbeatDiagnostics` and per-subscriber `SubscriberStats`.
//! 2. Why it exists: Gives the GPUI Diagnostics Inspector live visibility into tick cadence and faults.
//! 3. Architectural boundaries: Pure snapshot structs; zero async runtime calls.
//! 4. Dependencies: `chrono`.
//! 5. Relationships: Published via `tokio::sync::watch` from `HeartbeatService` and read by `crates/ui`.

use chrono::{DateTime, Utc};

/// Execution telemetry for a single registered heartbeat subscriber.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriberStats {
    /// Unique subscriber identifier.
    pub id: String,
    /// Configured execution cadence in milliseconds.
    pub cadence_ms: u64,
    /// Configured timeout in milliseconds.
    pub timeout_ms: u64,
    /// Whether an execution is currently in flight.
    pub currently_running: bool,
    /// Timestamp of the last completed or failed execution.
    pub last_run_at: Option<DateTime<Utc>>,
    /// Duration of the last execution in milliseconds.
    pub last_duration_ms: Option<u64>,
    /// Exponential moving average duration in milliseconds.
    pub avg_duration_ms: f64,
    /// Total completed invocations.
    pub run_count: u64,
    /// Total invocations returning `Err`.
    pub error_count: u64,
    /// Total invocations terminated by timeout.
    pub timeout_count: u64,
    /// Total invocations terminated by panic.
    pub panic_count: u64,
    /// Total scheduled dispatches skipped because the prior run had not finished.
    pub overlap_skip_count: u64,
    /// Most recent error, timeout, or panic description.
    pub last_error: Option<String>,
}

/// Global heartbeat scheduler diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HeartbeatDiagnostics {
    /// Monotonic 1-second tick counter since startup.
    pub tick_seq: u64,
    /// Timestamp of the latest tick.
    pub last_tick_at: Option<DateTime<Utc>>,
    /// Ordered per-subscriber telemetry.
    pub subscribers: Vec<SubscriberStats>,
}
