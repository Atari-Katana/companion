//! Optional Dreadnought-assisted Tier-2 disambiguation and semantic classification.
//!
//! 1. Responsibility: Refines or classifies `ClassificationDecision`s via shared `DreadnoughtClient`.
//! 2. Why it exists: Handles ambiguous and nuanced semantic turns cleanly via the loaded chat model.
//! 3. Architectural boundaries: Async helpers; `disambiguate_with_dreadnought` gates on `uncertain`.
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
    run_llm_classification(
        client,
        model_id,
        text,
        initial,
        "dreadnought Tier-2 disambiguation",
    )
    .await
}

/// Runs Dreadnought semantic classification on any turn with at least 4 words, falling back to `initial` on failure.
pub async fn classify_with_dreadnought_async(
    client: &DreadnoughtClient,
    model_id: Option<String>,
    text: &str,
    initial: ClassificationDecision,
) -> ClassificationDecision {
    let min_words = companion_core::tuning::current_tuning()
        .context
        .classifier_llm_min_words as usize;
    if text.split_whitespace().count() < min_words {
        return initial;
    }
    run_llm_classification(
        client,
        model_id,
        text,
        initial,
        "dreadnought semantic classification",
    )
    .await
}

async fn run_llm_classification(
    client: &DreadnoughtClient,
    model_id: Option<String>,
    text: &str,
    initial: ClassificationDecision,
    rationale: &'static str,
) -> ClassificationDecision {
    let ctx_cfg = companion_core::tuning::current_tuning().context.clone();
    let req = ChatRequest {
        model: model_id,
        temperature: Some(0.0),
        max_completion_tokens: Some(u32::try_from(ctx_cfg.classifier_llm_max_tokens).unwrap_or(48)),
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
        companion_core::tuning::global_telemetry().record_classifier(false);
        tracing::debug!("Tier-2 classifier returned non-JSON; keeping Tier-1 decision");
        return initial;
    };
    let Some(category) = map_category(&parsed.category) else {
        companion_core::tuning::global_telemetry().record_classifier(false);
        return initial;
    };
    companion_core::tuning::global_telemetry().record_classifier(true);

    let conf = if parsed.confidence.is_finite() {
        parsed.confidence.clamp(0.0, 1.0)
    } else {
        default_conf()
    };
    ClassificationDecision {
        category,
        target: category.default_target(),
        confidence: conf,
        uncertain: conf < ctx_cfg.classifier_uncertainty_threshold as f32,
        rationale,
    }
}

fn map_category(raw: &str) -> Option<PersistenceCategory> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "long_term_semantic" => Some(PersistenceCategory::LongTermSemantic),
        "episodic_memory" => Some(PersistenceCategory::EpisodicMemory),
        "relationship_history" => Some(PersistenceCategory::RelationshipHistory),
        "temporary_context" => Some(PersistenceCategory::TemporaryContext),
        "active_task_context" => Some(PersistenceCategory::ActiveTaskContext),
        "always_injected_operational" => Some(PersistenceCategory::AlwaysInjectedOperational),
        "ephemeral" => Some(PersistenceCategory::Ephemeral),
        _ => None,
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
