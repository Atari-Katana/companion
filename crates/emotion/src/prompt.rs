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
    let intensity = describe_intensity(current);

    let (primary, paren) = if intensity == "subtle" && basic.en_name == "Neutral" {
        (basic.en_name, None)
    } else {
        let ctx = CompoundContext {
            direction: direction.clone(),
            has_memory_cue,
            basic_label: basic.name,
        };
        if let Some(ce) = classify_compound(current, &ctx) {
            (ce.en_name, Some(basic.en_name))
        } else if let Some(mx) = detect_mixed_emotion(current) {
            (mx.en_name, Some(basic.en_name))
        } else {
            (basic.en_name, None)
        }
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

    const DOMAIN_GUARD: &str =
        " Affective state guides tone only and never establishes autobiographical facts.";
    let emotion_len = match paren {
        Some(b) => primary.len() + 3 + b.len(),
        None => primary.len(),
    };
    let cap = 31
        + intensity.len()
        + 1
        + emotion_len
        + 2
        + dir_phrase.len()
        + 2
        + tone_hint.len()
        + DOMAIN_GUARD.len();
    let mut out = String::with_capacity(cap);
    out.push_str("Current affective disposition: ");
    out.push_str(intensity);
    out.push(' ');
    out.push_str(primary);
    if let Some(b) = paren {
        out.push_str(" (");
        out.push_str(b);
        out.push(')');
    }
    out.push_str(", ");
    out.push_str(dir_phrase);
    out.push_str(". ");
    out.push_str(tone_hint);
    out.push_str(DOMAIN_GUARD);
    out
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
        assert!(prose.contains("never establishes autobiographical facts"));
        assert!(!prose.contains("pleasure"));
        assert!(!prose.contains("0.55"));
    }

    fn reference_project_to_english_prose(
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
            "Current affective disposition: {intensity} {emotion_phrase}, {dir_phrase}. {tone_hint} Affective state guides tone only and never establishes autobiographical facts."
        )
    }

    #[test]
    fn optimized_prose_matches_reference_across_states() {
        let states = [
            [0.0, 0.0, 0.0],
            [0.55, 0.25, -0.15],
            [-0.6, 0.6, 0.4],
            [-0.5, -0.1, -0.2],
            [0.2, 0.6, 0.2],
            [0.2, -0.4, 0.1],
            [0.45, -0.3, 0.2],
        ];
        let dirs = [
            EmotionDirection::SelfDirected,
            EmotionDirection::UserDirected,
            EmotionDirection::MemoryDirected,
            EmotionDirection::Neutral,
        ];
        for pad in states {
            let engine = EmotionEngine::new(EmotionState::from_pad(pad), 0.05).with_seed(7);
            for dir in &dirs {
                for cue in [false, true] {
                    assert_eq!(
                        project_to_english_prose(&engine, dir.clone(), cue),
                        reference_project_to_english_prose(&engine, dir.clone(), cue),
                    );
                }
            }
        }
    }
}
