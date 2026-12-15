//! Optional Dreadnought-assisted Tier-2 disambiguation for uncertain classifications.
//!
//! 1. Responsibility: Refines low-confidence `ClassificationDecision`s via shared `DreadnoughtClient`.
//! 2. Why it exists: Handles ambiguous edge prompts cleanly without running any external classifier model.
//! 3. Architectural boundaries: Async helper invoked only when `initial.uncertain == true`.
//! 4. Dependencies: `serde`, `serde_json`, `tracing`, `companion-engine`.
//! 5. Relationships: Complements `classifier.rs`; never required by Tier-1 deterministic unit tests.

use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, default_chat_stop_sequences,
};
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
        stop: default_chat_stop_sequences(),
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
    let Some(parsed) = parse_classification_json(&resp.content) else {
        tracing::debug!("Tier-2 classifier returned non-JSON; keeping Tier-1 decision");
        return initial;
    };

    let normalized = parsed.category.trim().to_ascii_lowercase();
    let category = match normalized.as_str() {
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

fn parse_classification_json(raw: &str) -> Option<LlmClassificationJson> {
    let trimmed = raw.trim();
    if let Ok(parsed) = serde_json::from_str::<LlmClassificationJson>(trimmed) {
        return Some(parsed);
    }

    let mut rest = trimmed;
    while let Some(fence_start) = rest.find("```") {
        let after_fence = &rest[fence_start + 3..];
        let body_start = after_fence
            .find('\n')
            .map_or(after_fence.len(), |nl| nl + 1);
        let after_tag = &after_fence[body_start..];
        if let Some(fence_end) = after_tag.find("```") {
            let candidate = after_tag[..fence_end].trim();
            if let Ok(parsed) = serde_json::from_str::<LlmClassificationJson>(candidate) {
                return Some(parsed);
            }
            rest = &after_tag[fence_end + 3..];
        } else {
            let candidate = after_tag.trim();
            if let Ok(parsed) = serde_json::from_str::<LlmClassificationJson>(candidate) {
                return Some(parsed);
            }
            break;
        }
    }

    for (idx, ch) in trimmed.char_indices() {
        if ch == '{'
            && let Some(end_idx) = find_balanced_object_end(trimmed, idx)
            && let Ok(parsed) =
                serde_json::from_str::<LlmClassificationJson>(&trimmed[idx..=end_idx])
        {
            return Some(parsed);
        }
    }
    None
}

fn find_balanced_object_end(s: &str, start: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escape = false;

    for (rel_idx, ch) in s[start..].char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + rel_idx);
                }
            }
            _ => {}
        }
    }
    None
}
