#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Closed-loop Companion autotuner firing every 5 heartbeats over the 108-point catalog.
//!
//! 1. Responsibility: Evaluates throughput & accuracy telemetry, runs bounded local microbenchmarks, proposes candidate parameter adjustments, and rolls back regressions automatically.
//! 2. Why it exists: Continuously adapts all 10 Companion runtime domains for peak throughput and output accuracy without restarts or synthetic approximations.
//! 3. Architectural boundaries: Service optimization crate depending only on `companion-core` and `companion-heartbeat`.
//! 4. Dependencies: `async-trait`, `chrono`, `companion-core`, `companion-heartbeat`, `serde`, `tokio`, `tracing`.
//! 5. Relationships: Registered on `HeartbeatService` inside `crates/app/src/runtime.rs`.

pub mod engine;
pub mod microbench;
pub mod objective;
pub mod subscriber;

pub use engine::{AutotuneCycleReport, CompanionAutotuner};
pub use microbench::{MicrobenchMetrics, run_local_microbenchmarks};
pub use objective::{AutotuneObjectiveScore, score_objective};
pub use subscriber::{AutotuneHeartbeatSubscriber, PersistProfileCallback};
