#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Persona-scoped affective state engine built on `atrium-emotion`.
//!
//! 1. Responsibility: Manages per-persona PAD emotion progression, deterministic text affect mapping, and snapshots.
//! 2. Why it exists: Keeps affective state isolated per persona and projects it as natural language.
//! 3. Architectural boundaries: Domain service wrapping `atrium-emotion`; zero GPU models, SQLite, or UI deps.
//! 4. Dependencies: `atrium-emotion`, `companion-core`, `serde`, `serde_json`, `thiserror`.
//! 5. Relationships: Owned per active persona by `crates/persona`, ticked by `heartbeat`, inspected by `ui`.

pub mod llm_appraisal;
pub mod mapper;
pub mod prompt;
pub mod session;

pub use atrium_emotion::{EmotionDirection, EmotionState};
pub use llm_appraisal::{
    EmotionAppraisalResult, ParsedAppraisal, build_appraisal_messages, parse_appraisal_json,
};
pub use session::{EmotionDeltaReport, EmotionError, EmotionInspectorState, PersonaEmotionSession};
