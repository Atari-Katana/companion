#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! 7-category contextual persistence classifier and token-budgeted prompt assembly.
//!
//! 1. Responsibility: Classifies turn data for memory routing and packs budgeted prompts safely.
//! 2. Why it exists: Prevents Engram bloat from ephemeral filler and enforces prompt headroom invariants.
//! 3. Architectural boundaries: Service crate; `classifier` is pure CPU without LLM dependencies.
//! 4. Dependencies: `dreadnought-{core,engine,memory}`, `jamjet-engram`, `serde`, `serde_json`, `tracing`.
//! 5. Relationships: Called in `crates/app/src/turn_runner.rs` before Dreadnought generation and post-turn extraction.

pub mod assembler;
pub mod classifier;
pub mod llm_tier;

pub use assembler::{AssembledPrompt, ContextAssembler, ContextBudgetConfig, ContextInputs};
pub use classifier::{
    ClassificationDecision, PersistenceCategory, PersistenceClassifier, PersistenceTarget,
};
pub use llm_tier::disambiguate_with_dreadnought;
