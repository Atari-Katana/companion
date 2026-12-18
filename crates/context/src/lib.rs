#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! 7-category contextual persistence classifier and token-budgeted prompt assembly.
//!
//! 1. Responsibility: Classifies turn data for memory routing and packs budgeted prompts safely.
//! 2. Why it exists: Prevents Engram bloat from ephemeral filler and enforces prompt headroom invariants.
//! 3. Architectural boundaries: Service crate; `classifier` is pure CPU without LLM dependencies.
//! 4. Dependencies: `companion-{core,engine,memory}`, `jamjet-engram`, `serde`, `serde_json`, `tracing`.
//! 5. Relationships: Called in `crates/app/src/turn_runner.rs` before Dreadnought generation and post-turn extraction.

pub mod assembler;
pub mod classifier;
pub mod evidence_format;
pub mod history;
pub mod llm_tier;
pub mod token_counter;

pub use assembler::{AssembledPrompt, ContextAssembler, ContextBudgetConfig, ContextInputs};
pub use classifier::{
    ClassificationDecision, PersistenceCategory, PersistenceClassifier, PersistenceTarget,
};
pub use evidence_format::{
    EPISTEMIC_GROUNDING_INSTRUCTIONS, build_evicted_history_excerpt, format_evidence_bundle,
    format_recalled_facts_with_epistemic,
};
pub use history::{
    CanonicalMessage, CanonicalRole, HistoryPolicy, build_prior_history_messages,
    drop_orphaned_leading_assistants, filter_history_records, neutralize_control_tokens,
    normalize_historical_assistant_content, to_wire_history_message,
};
pub use llm_tier::{classify_with_dreadnought_async, disambiguate_with_dreadnought};
pub use token_counter::CalibratedTokenCounter;
