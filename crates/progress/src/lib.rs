#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Centralized operation progress tracking and visibility-threshold evaluation.
//!
//! 1. Responsibility: Tracks active long-running operations, cancellation tokens, elapsed timers, and errors.
//! 2. Why it exists: Prevents ad-hoc spinners and ensures slow operations open a unified progress window.
//! 3. Architectural boundaries: Service layer; zero GPUI dependencies, communicates via `watch` snapshots.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `tracing`, `dreadnought-core`.
//! 5. Relationships: Consumed by `crates/ui` (`ProgressWindowView`) and `crates/app` / background services.

pub mod model;
pub mod service;

pub use model::{
    OperationFailure, OperationKind, OperationProgress, OperationRecord, OperationStatus,
    ProgressSnapshot,
};
pub use service::{OperationHandle, ProgressService};
