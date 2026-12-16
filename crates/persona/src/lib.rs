#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Versioned persona management, safeguarded CRUD, and atomic persona switching.
//!
//! 1. Responsibility: Owns active persona state, coordinates emotion snapshots, and switches atomically.
//! 2. Why it exists: Guarantees zero cross-persona bleed across conversations, emotions, and Engram memory.
//! 3. Architectural boundaries: Service layer; depends on `core`, `storage`, `emotion`, `memory`.
//! 4. Dependencies: `tokio`, `thiserror`, `tracing`, `companion-{core,emotion,memory,storage}`.
//! 5. Relationships: Orchestrated by `crates/app` and driven by `crates/ui` Persona Manager actions.

pub mod error;
pub mod manager;
mod manager_conv;
mod manager_emotion;

pub use error::PersonaError;
pub use manager::{ActivePersonaSnapshot, PersonaCreateParams, PersonaManager};
