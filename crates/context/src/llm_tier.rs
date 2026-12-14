//! Optional Dreadnought-assisted Tier-2 disambiguation for uncertain classifications.
//!
//! 1. Responsibility: Refines low-confidence `ClassificationDecision`s via shared `DreadnoughtClient`.
//! 2. Why it exists: Handles ambiguous edge prompts cleanly without running any external classifier model.
//! 3. Architectural boundaries: Async helper invoked only when `initial.uncertain == true`.
//! 4. Dependencies: `serde`, `serde_json`, `tracing`, `companion-engine`.
//! 5. Relationships: Complements `classifier.rs`; never required by Tier-1 deterministic unit tests.

use companion_engine::{ChatPromptMessage, ChatRequest, DreadnoughtClient};
use serde::Deserialize;

use crate::classifier::{ClassificationDecision, PersistenceCategory};

#[derive(Debug, Deserialize)]
struct LlmClassificationJson {
    category: String,
    #[serde(default = "default_conf")]
    confidence: f32,
}

const fn default_conf() -> f32 {
    0.75
}

/// Calls Dreadnought only if `initial.uncertain` is true, falling back cleanly to `initial` on failure.
pub async fn disambiguate_with_dreadnought(
    client: &DreadnoughtClient,
    model_id: Option<String>,
    text: &str,
    initial: ClassificationDecision,
) -> ClassificationDecision {
    if !initial.uncertain {
        return initial;
    }

    let req = ChatRequest {
        model: model_id,
        temperature: Some(0.0),
        max_completion_tokens: Some(128),
        ..ChatRequest::new(vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: "Classify the user turn into one JSON object {\"category\": \"<name>\", \"confidence\": <0..1>}. Valid categories: long_term_semantic, episodic_memory, relationship_history, temporary_context, active_task_context, always_injected_operational, ephemeral.".to_owned(),
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: text.to_owned(),
            },
        ])
    };

    let Ok(resp) = client.chat_complete(req).await else {
        return initial;
    };
    let raw = resp.content.trim();
    let sliced = raw
        .strip_prefix("```json")
        .or_else(|| raw.strip_prefix("```"))
        .map_or(raw, |s| s.trim().strip_suffix("```").unwrap_or(s).trim());
    let Ok(parsed) = serde_json::from_str::<LlmClassificationJson>(sliced) else {
        tracing::debug!("Tier-2 classifier returned non-JSON; keeping Tier-1 decision");
        return initial;
    };

    let category = match parsed.category.trim() {
        "long_term_semantic" => PersistenceCategory::LongTermSemantic,
        "episodic_memory" => PersistenceCategory::EpisodicMemory,
        "relationship_history" => PersistenceCategory::RelationshipHistory,
        "temporary_context" => PersistenceCategory::TemporaryContext,
        "active_task_context" => PersistenceCategory::ActiveTaskContext,
        "always_injected_operational" => PersistenceCategory::AlwaysInjectedOperational,
        "ephemeral" => PersistenceCategory::Ephemeral,
        _ => return initial,
    };

    let conf = parsed.confidence.clamp(0.0, 1.0);
    ClassificationDecision {
        category,
        target: category.default_target(),
        confidence: conf,
        uncertain: conf < 0.65,
        rationale: "dreadnought Tier-2 disambiguation",
    }
}
