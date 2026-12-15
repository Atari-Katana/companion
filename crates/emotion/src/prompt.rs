//! Natural-language English projection of `atrium-emotion` state for prompt injection.
//!
//! 1. Responsibility: Translates PAD coordinates, compound emotions, and direction into concise English prose.
//! 2. Why it exists: Avoids raw internal structs or mixed-language output in LLM system prompts (ADR-005).
//! 3. Architectural boundaries: Pure projection over `atrium-emotion` types.
//! 4. Dependencies: `atrium-emotion`.
//! 5. Relationships: Called by `PersonaEmotionSession::to_prompt_prose`.

use atrium_emotion::{
    CompoundContext, EmotionDirection, EmotionEngine, EmotionState, classify_compound,
    detect_mixed_emotion,
};

/// Projects the engine's current affective state into concise natural-language English prose.
#[must_use]
pub fn project_to_english_prose(
    engine: &EmotionEngine,
    direction: EmotionDirection,
    has_memory_cue: bool,
) -> String {
    let current = engine.current();
    let basic = engine.current_label();
    let ctx = CompoundContext {
        direction: direction.clone(),
        has_memory_cue,
        basic_label: basic.name,
    };

    let compound = classify_compound(current, &ctx);
    let mixed = detect_mixed_emotion(current);
    let intensity = describe_intensity(current);

    let emotion_phrase = if intensity == "subtle" && basic.en_name == "Neutral" {
        basic.en_name.to_owned()
    } else if let Some(ce) = compound {
        format!("{} ({})", ce.en_name, basic.en_name)
    } else if let Some(mx) = mixed {
        format!("{} ({})", mx.en_name, basic.en_name)
    } else {
        basic.en_name.to_owned()
    };

    let dir_phrase = match direction {
        EmotionDirection::SelfDirected => "oriented toward your own performance",
        EmotionDirection::UserDirected => "oriented warmly/attentively toward the user",
        EmotionDirection::MemoryDirected => "reflective of shared past context",
        EmotionDirection::Neutral => "balanced and situational",
    };

    let tone_hint = if current.pleasure < -0.35 && current.arousal > 0.45 {
        "Respond calmly, empathetically, and constructively without escalating tension."
    } else if current.pleasure < -0.35 {
        "Respond empathetically and thoughtfully without losing clarity."
    } else if current.arousal > 0.45 {
        "Respond with engaged, alert energy."
    } else if current.arousal < -0.25 {
        "Respond with a calm, unhurried cadence."
    } else {
        "Keep tone natural, grounded, and attentive."
    };

    format!(
        "Current affective disposition: {intensity} {emotion_phrase}, {dir_phrase}. {tone_hint}"
    )
}

fn describe_intensity(state: &EmotionState) -> &'static str {
    let mag = (state.pleasure * state.pleasure
        + state.arousal * state.arousal
        + state.dominance * state.dominance)
        .sqrt();
    if mag < 0.15 {
        "subtle"
    } else if mag < 0.55 {
        "mild"
    } else if mag < 0.95 {
        "moderate"
    } else {
        "strong"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_clean_english_prose_without_raw_pad_numbers() {
        let mut engine = EmotionEngine::new(EmotionState::new(0.0, 0.0, 0.0), 0.05).with_seed(42);
        engine.affect(&EmotionState::new(0.55, 0.25, -0.15));
        let prose = project_to_english_prose(&engine, EmotionDirection::UserDirected, false);
        assert!(prose.contains("Current affective disposition:"));
        assert!(!prose.contains("pleasure"));
        assert!(!prose.contains("0.55"));
    }
}
