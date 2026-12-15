//! LLM post-turn emotional appraisal prompt builder and resilient JSON parser.
//!
//! 1. Responsibility: Builds appraisal messages for Dreadnought and parses/clamps PAD delta JSON.
//! 2. Why it exists: Enables subtle post-turn affective shifts from nuanced exchanges without HTTP deps in `companion-emotion`.
//! 3. Architectural boundaries: Pure prompt construction and JSON parsing; zero network or engine runtime dependencies.
//! 4. Dependencies: `atrium-emotion`, `serde`, `serde_json`.
//! 5. Relationships: Consumed by `crates/app/src/emotion_appraisal.rs` and `PersonaEmotionSession::apply_external_appraisal`.

use atrium_emotion::{EmotionDirection, EmotionState};
use serde::Deserialize;

/// Maximum per-axis magnitude allowed for a single post-turn LLM appraisal delta.
pub const MAX_APPRAISAL_DELTA: f32 = 0.35;

/// Raw JSON schema deserialized from the LLM post-turn appraisal response.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ParsedAppraisal {
    /// Change in pleasure in `[-0.35, 0.35]`.
    pub d_pleasure: f32,
    /// Change in arousal in `[-0.35, 0.35]`.
    pub d_arousal: f32,
    /// Change in dominance in `[-0.35, 0.35]`.
    pub d_dominance: f32,
    /// Direction tag (`"user_directed"`, `"self_directed"`, `"memory_directed"`, or `"neutral"`).
    #[serde(default, alias = "direction")]
    pub direction_tag: String,
    /// Whether the exchange carried a shared memory or nostalgia cue.
    #[serde(default)]
    pub has_memory_cue: bool,
}

/// Validated, clamped, and typed result of a post-turn LLM emotional appraisal.
#[derive(Debug, Clone)]
pub struct EmotionAppraisalResult {
    /// Bounded PAD delta (`[-0.35, 0.35]` per axis).
    pub delta: EmotionState,
    /// Mapped affective direction.
    pub direction: EmotionDirection,
    /// Whether the exchange evoked a memory or nostalgia cue.
    pub has_memory_cue: bool,
}

impl PartialEq for EmotionAppraisalResult {
    fn eq(&self, other: &Self) -> bool {
        self.delta.pleasure == other.delta.pleasure
            && self.delta.arousal == other.delta.arousal
            && self.delta.dominance == other.delta.dominance
            && self.direction == other.direction
            && self.has_memory_cue == other.has_memory_cue
    }
}

/// Builds the `(role, content)` system and user messages for post-turn PAD appraisal.
#[must_use]
pub fn build_appraisal_messages(user_text: &str, assistant_text: &str) -> Vec<(String, String)> {
    let system = concat!(
        "You appraise the subtle emotional shift of an AI companion after a conversational exchange. ",
        "Output ONLY a single JSON object with no surrounding prose or markdown, using this exact schema: ",
        "{\"d_pleasure\": <-0.35..0.35>, \"d_arousal\": <-0.35..0.35>, \"d_dominance\": <-0.35..0.35>, ",
        "\"direction_tag\": \"user_directed\"|\"self_directed\"|\"memory_directed\"|\"neutral\", ",
        "\"has_memory_cue\": true|false}. ",
        "Reflect only subtle shifts (0.0 for neutral axes). ",
        "Use \"user_directed\" when feelings center on the user, \"self_directed\" when focused on the companion's own performance, ",
        "\"memory_directed\" when evoking shared past context, or \"neutral\" otherwise."
    )
    .to_owned();

    let user = format!("User message:\n{user_text}\n\nCompanion reply:\n{assistant_text}");

    vec![("system".to_owned(), system), ("user".to_owned(), user)]
}

/// Parses raw, markdown-fenced, or prose-wrapped LLM output into a clamped [`EmotionAppraisalResult`].
#[must_use]
pub fn parse_appraisal_json(raw: &str) -> Option<EmotionAppraisalResult> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(parsed) = serde_json::from_str::<ParsedAppraisal>(trimmed) {
        return convert_parsed(parsed);
    }

    // Check markdown fenced blocks (```json, ```JSON, or plain ```).
    let mut rest = trimmed;
    while let Some(fence_start) = rest.find("```") {
        let after_fence = &rest[fence_start + 3..];
        let body_start = after_fence
            .find('\n')
            .map_or(after_fence.len(), |nl| nl + 1);
        let after_tag = &after_fence[body_start..];
        if let Some(fence_end) = after_tag.find("```") {
            let candidate = after_tag[..fence_end].trim();
            if let Ok(parsed) = serde_json::from_str::<ParsedAppraisal>(candidate) {
                return convert_parsed(parsed);
            }
            rest = &after_tag[fence_end + 3..];
        } else {
            let candidate = after_tag.trim();
            if let Ok(parsed) = serde_json::from_str::<ParsedAppraisal>(candidate) {
                return convert_parsed(parsed);
            }
            break;
        }
    }

    // String-literal-aware balanced {...} extraction for prose wrappers.
    for (idx, ch) in trimmed.char_indices() {
        if ch == '{'
            && let Some(end_idx) = find_balanced_object_end(trimmed, idx)
            && let Ok(parsed) = serde_json::from_str::<ParsedAppraisal>(&trimmed[idx..=end_idx])
        {
            return convert_parsed(parsed);
        }
    }

    None
}

fn convert_parsed(parsed: ParsedAppraisal) -> Option<EmotionAppraisalResult> {
    if !parsed.d_pleasure.is_finite()
        || !parsed.d_arousal.is_finite()
        || !parsed.d_dominance.is_finite()
    {
        return None;
    }

    let max_delta = (companion_core::tuning::current_tuning()
        .emotion
        .max_appraisal_delta as f32)
        .clamp(0.05, 0.75);
    let delta = EmotionState::new(
        parsed.d_pleasure.clamp(-max_delta, max_delta),
        parsed.d_arousal.clamp(-max_delta, max_delta),
        parsed.d_dominance.clamp(-max_delta, max_delta),
    );
    let direction = match parsed.direction_tag.trim().to_ascii_lowercase().as_str() {
        "user_directed" | "user" => EmotionDirection::UserDirected,
        "self_directed" | "self" => EmotionDirection::SelfDirected,
        "memory_directed" | "memory" => EmotionDirection::MemoryDirected,
        _ => EmotionDirection::Neutral,
    };
    let has_memory_cue = parsed.has_memory_cue || direction == EmotionDirection::MemoryDirected;

    Some(EmotionAppraisalResult {
        delta,
        direction,
        has_memory_cue,
    })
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
