#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Proactive, salience-ranked, anti-fatigue Attention Beacons engine (§4.14).
//!
//! 1. Responsibility: Manages beacon lifecycle, salience math, deduplication, cooldowns, Quiet Hours, and prompt context injection.
//! 2. Why it exists: Bridges background subsystem signals to GPUI focus and persona awareness without popup spam.
//! 3. Architectural boundaries: Pure service engine over `dreadnought-storage`; zero GPUI, HTTP, or Rig dependencies.
//! 4. Dependencies: `chrono`, `dreadnought-{core,storage}`, `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`.
//! 5. Relationships: Triggered by `crates/app` heartbeat & `EventBus`; queried by `crates/agents` and `crates/ui/src/beacons`.

pub mod engine;
pub mod error;
mod evaluator;
pub mod lifecycle;
pub mod producers;
pub mod salience;

pub use engine::{BeaconDraft, BeaconService, EmitOutcome, TickEvaluationSummary};
pub use error::BeaconError;
pub use lifecycle::{TransitionAction, validate_and_apply_transition};
pub use producers::handle_domain_event;
pub use salience::{SalienceInput, compute_salience};
