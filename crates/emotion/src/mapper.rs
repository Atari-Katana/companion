//! Deterministic pure-Rust text and event to PAD affect mapper.
//!
//! 1. Responsibility: Maps conversational text and application events into bounded `EmotionState` deltas.
//! 2. Why it exists: Avoids loading any extra GPU/ML sentiment model while remaining deterministic and testable.
//! 3. Architectural boundaries: Pure lexical/heuristic affect projection.
//! 4. Dependencies: `atrium-emotion`.
//! 5. Relationships: Called by `PersonaEmotionSession::apply_user_message`.

use atrium_emotion::{EmotionDirection, EmotionState, infer_direction};

/// Output of mapping a user message to an affective delta and direction.
#[derive(Debug, Clone)]
pub struct MappedAffect {
    /// Bounded PAD delta (`[-0.5, 0.5]` per axis).
    pub delta: EmotionState,
    /// Inferred affective direction.
    pub direction: EmotionDirection,
    /// Whether the text carried an explicit memory/nostalgia cue.
    pub has_memory_cue: bool,
}

const POSITIVE_WORDS: &[(&str, f32, f32)] = &[
    ("thank", 0.18, 0.06),
    ("thanks", 0.18, 0.06),
    ("thankful", 0.20, 0.06),
    ("grateful", 0.22, 0.08),
    ("awesome", 0.20, 0.14),
    ("great", 0.15, 0.08),
    ("love", 0.22, 0.12),
    ("happy", 0.20, 0.10),
    ("nice", 0.12, 0.04),
    ("excellent", 0.18, 0.10),
    ("helpful", 0.16, 0.05),
    ("solved", 0.18, 0.12),
    ("fixed", 0.16, 0.10),
    ("proud", 0.18, 0.10),
    ("calm", 0.08, -0.12),
    ("relax", 0.10, -0.14),
    ("relaxed", 0.10, -0.14),
];

const NEGATIVE_WORDS: &[(&str, f32, f32, f32)] = &[
    ("unhappy", -0.22, 0.05, -0.10),
    ("upset", -0.20, 0.12, -0.06),
    ("disappointed", -0.18, 0.04, -0.08),
    ("broken", -0.18, 0.14, -0.05),
    ("crash", -0.22, 0.20, -0.10),
    ("error", -0.14, 0.12, -0.04),
    ("fail", -0.16, 0.12, -0.08),
    ("failed", -0.16, 0.12, -0.08),
    ("frustrated", -0.22, 0.18, -0.06),
    ("angry", -0.25, 0.24, 0.10),
    ("sad", -0.22, -0.10, -0.14),
    ("worried", -0.16, 0.16, -0.16),
    ("urgent", -0.06, 0.24, 0.04),
    ("sorry", -0.10, 0.02, -0.12),
    ("miss", -0.10, -0.06, -0.10),
    ("terrible", -0.24, 0.16, -0.08),
];

const NEGATION_WORDS: &[&str] = &[
    "not",
    "no",
    "never",
    "don't",
    "didn't",
    "isn't",
    "wasn't",
    "aren't",
    "can't",
    "won't",
    "couldn't",
    "wouldn't",
    "shouldn't",
    "hardly",
    "neither",
];

const MEMORY_CUES: &[&str] = &[
    "remember",
    "back then",
    "used to",
    "last time",
    "previously",
    "earlier",
    "nostalgia",
];

/// Deterministically maps user text to a PAD delta and [`EmotionDirection`].
#[must_use]
pub fn map_text_to_affect(text: &str) -> MappedAffect {
    let lower = text.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphabetic() && c != '\'')
        .map(|tok| tok.trim_matches('\''))
        .filter(|tok| !tok.is_empty())
        .collect();
    let normalized = format!(" {} ", tokens.join(" "));

    let mut dp = 0.0_f32;
    let mut da = 0.0_f32;
    let mut dd = 0.0_f32;

    for (idx, &tok) in tokens.iter().enumerate() {
        let start = idx.saturating_sub(2);
        let negated = tokens[start..idx]
            .iter()
            .any(|prev| NEGATION_WORDS.contains(prev));

        for &(kw, p, a) in POSITIVE_WORDS {
            if tok == kw {
                if negated {
                    dp -= p * 0.75;
                    da += a.abs() * 0.25;
                    dd -= 0.04;
                } else {
                    dp += p;
                    da += a;
                    dd += 0.04;
                }
            }
        }
        for &(kw, p, a, d) in NEGATIVE_WORDS {
            if tok == kw {
                if negated {
                    dp -= p * 0.35;
                } else {
                    dp += p;
                    da += a;
                    dd += d;
                }
            }
        }
    }

    if text.contains('!') {
        da += 0.08;
    }
    if text.contains('?') {
        da += 0.05;
    }

    let mut direction = infer_direction(text);
    if direction == EmotionDirection::Neutral {
        if tokens.contains(&"you")
            || tokens.contains(&"thanks")
            || tokens.contains(&"thank")
            || normalized.contains(" help me ")
        {
            direction = EmotionDirection::UserDirected;
        } else if normalized.contains(" i did ")
            || tokens.contains(&"my")
            || normalized.contains(" i feel ")
        {
            direction = EmotionDirection::SelfDirected;
        }
    }
    let has_memory_cue = MEMORY_CUES
        .iter()
        .any(|kw| normalized.contains(&format!(" {kw} ")))
        || direction == EmotionDirection::MemoryDirected;

    MappedAffect {
        delta: EmotionState::new(
            dp.clamp(-0.5, 0.5),
            da.clamp(-0.5, 0.5),
            dd.clamp(-0.5, 0.5),
        ),
        direction,
        has_memory_cue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_gratitude_and_frustration_deterministically() {
        let pos = map_text_to_affect("Thank you, that was awesome and solved it!");
        assert!(pos.delta.pleasure > 0.2);
        assert!(pos.delta.arousal > 0.1);
        assert_eq!(pos.direction, EmotionDirection::UserDirected);

        let neg = map_text_to_affect("This is broken and causes a crash, I am worried.");
        assert!(neg.delta.pleasure < -0.2);
        assert!(neg.delta.arousal > 0.2);
    }
}
