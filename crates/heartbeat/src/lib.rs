#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Centralized 1-second isolated async heartbeat scheduler and diagnostics.
//!
//! 1. Responsibility: Drives periodic background subscribers from a single 1s Tokio interval loop.
//! 2. Why it exists: Prevents timer sprawl, tick backlogs, slow-subscriber stacking, and panic cascades.
//! 3. Architectural boundaries: Background service scheduler; zero GPUI or UI-thread dependencies.
//! 4. Dependencies: `tokio`, `tokio-util`, `async-trait`, `chrono`, `thiserror`, `tracing`, `dreadnought-core`.
//! 5. Relationships: Drives background tasks for `engine`, `storage`, and future `emotion`/`library`/`memory`/`calendar`/`beacons`.

pub mod diagnostics;
pub mod error;
pub mod scheduler;

pub use diagnostics::{HeartbeatDiagnostics, SubscriberStats};
pub use error::SubscriberError;
pub use scheduler::{HeartbeatContext, HeartbeatService, HeartbeatSubscriber};
