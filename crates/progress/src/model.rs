//! Domain models for centralized progress tracking.
//!
//! 1. Responsibility: Defines `OperationKind`, `OperationProgress`, `OperationRecord`, and `ProgressSnapshot`.
//! 2. Why it exists: Separates reactive progress telemetry from UI widget implementations.
//! 3. Architectural boundaries: Pure snapshot structures.
//! 4. Dependencies: `chrono`, `dreadnought-core`, `std::time::Instant`.
//! 5. Relationships: Emitted by `ProgressService` and rendered by `crates/ui`.

use std::time::Instant;

use chrono::{DateTime, Utc};
use dreadnought_core::OperationId;

/// Category of a tracked long-running operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    /// Connecting to or probing Dreadnought.
    EngineConnection,
    /// Model warmup / initial prompt evaluation.
    ModelWarmup,
    /// Scanning or ingesting `~/library` documents.
    LibraryIngestion,
    /// `jamjet-engram` memory consolidation cycle.
    MemoryConsolidation,
    /// Loading or switching persona state.
    PersonaLoad,
    /// Bulk data, calendar, or export operation.
    BulkOperation,
}

/// Progress representation of an active operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationProgress {
    /// Indeterminate activity with optional status subtitle.
    Indeterminate(Option<String>),
    /// Bounded determinate progress.
    Determinate {
        /// Completed units.
        completed: u64,
        /// Total expected units.
        total: u64,
    },
}

/// Lifecycle state of an operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationStatus {
    /// Currently executing.
    Running,
    /// Finished successfully.
    Completed,
    /// Aborted via cancellation token.
    Cancelled,
    /// Failed with an error message.
    Failed(String),
}

/// Public snapshot of an active operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationRecord {
    /// Unique operation identifier.
    pub id: OperationId,
    /// Human-readable operation description.
    pub label: String,
    /// Operation category.
    pub kind: OperationKind,
    /// Determinate or indeterminate progress state.
    pub state: OperationProgress,
    /// Monotonic start instant for accurate elapsed timing.
    pub started_at: Instant,
    /// Elapsed milliseconds since start.
    pub elapsed_ms: u64,
    /// Lifecycle status.
    pub status: OperationStatus,
    /// Whether cancellation is supported in the UI.
    pub cancellable: bool,
}

/// Failure record surfaced to the main application error banner when the progress window closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationFailure {
    /// Failed operation identifier.
    pub id: OperationId,
    /// Human-readable operation label.
    pub label: String,
    /// Exact failure message.
    pub error: String,
    /// Failure timestamp.
    pub failed_at: DateTime<Utc>,
}

/// Reactive snapshot consumed by the GPUI progress window and main error banner.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProgressSnapshot {
    /// Currently running operations.
    pub active: Vec<OperationRecord>,
    /// True when at least one active operation has exceeded `visibility_threshold_ms`.
    pub should_show_window: bool,
    /// Failures recorded for surfacing in the main application UI.
    pub recent_errors: Vec<OperationFailure>,
}
