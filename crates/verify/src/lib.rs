#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! 7-step Chain of Verification (CoV) pipeline with independent evidence checks.
//!
//! 1. Responsibility: Drafts internally, plans questions, checks evidence blindly, cross-checks, and revises.
//! 2. Why it exists: Eliminates unverified factual claims while never exposing unverified drafts as final answers.
//! 3. Architectural boundaries: Service crate orchestrating `DreadnoughtClient` and `EngramMemoryService`.
//! 4. Dependencies: `companion-{core,engine,memory}`, `serde_json`, `tokio`, `tokio-util`, `thiserror`.
//! 5. Relationships: Invoked conditionally by `crates/app/src/turn_runner.rs`; reports stored via `VerifyRepository`.

pub mod error;
mod helpers;
pub mod memory_grounding;
pub mod pipeline;

pub use error::VerifyError;
pub use memory_grounding::needs_memory_grounding;
pub use pipeline::{VerificationOutcome, VerificationPipeline, VerifyTurnRequest};
