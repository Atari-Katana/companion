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

const SINGLE_MEMORY_CUES: &[&str] = &["remember", "previously", "earlier", "nostalgia"];

const PAIR_MEMORY_CUES: &[(&str, &str)] = &[("back", "then"), ("used", "to"), ("last", "time")];

const fn alpha_bit(b: u8) -> u32 {
    1_u32 << ((b.to_ascii_lowercase().wrapping_sub(b'a')) & 31)
}

const fn word_list_first_mask(words: &[&str]) -> u32 {
    let mut mask = 0_u32;
    let mut idx = 0;
    while idx < words.len() {
        let bytes = words[idx].as_bytes();
        if !bytes.is_empty() {
            mask |= alpha_bit(bytes[0]);
        }
        idx += 1;
    }
    mask
}

const fn positive_first_mask() -> u32 {
    let mut mask = 0_u32;
    let mut idx = 0;
    while idx < POSITIVE_WORDS.len() {
        mask |= alpha_bit(POSITIVE_WORDS[idx].0.as_bytes()[0]);
        idx += 1;
    }
    mask
}

const fn negative_first_mask() -> u32 {
    let mut mask = 0_u32;
    let mut idx = 0;
    while idx < NEGATIVE_WORDS.len() {
        mask |= alpha_bit(NEGATIVE_WORDS[idx].0.as_bytes()[0]);
        idx += 1;
    }
    mask
}

const POSITIVE_FIRST_MASK: u32 = positive_first_mask();
const NEGATIVE_FIRST_MASK: u32 = negative_first_mask();
const NEGATION_FIRST_MASK: u32 = word_list_first_mask(NEGATION_WORDS);
const MEMORY_FIRST_MASK: u32 = word_list_first_mask(SINGLE_MEMORY_CUES);

/// Deterministically maps user text to a PAD delta and [`EmotionDirection`].
#[must_use]
pub fn map_text_to_affect(text: &str) -> MappedAffect {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    let mut dp = 0.0_f32;
    let mut da = 0.0_f32;
    let mut dd = 0.0_f32;

    let mut has_bang = false;
    let mut has_question = false;
    let mut prev1_negated = false;
    let mut prev2_negated = false;
    let mut prev_tok: &[u8] = b"";

    let mut direction = infer_direction(text);
    let check_direction = direction == EmotionDirection::Neutral;
    let mut has_user_cue = false;
    let mut has_self_cue = false;
    let mut has_memory_cue = direction == EmotionDirection::MemoryDirected;

    while i < len {
        while i < len {
            let b = bytes[i];
            if b.is_ascii_alphabetic() || b == b'\'' {
                break;
            }
            if b == b'!' {
                has_bang = true;
            } else if b == b'?' {
                has_question = true;
            }
            i += 1;
        }
        if i >= len {
            break;
        }

        let mut start = i;
        while i < len && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'\'') {
            i += 1;
        }
        let mut end = i;
        while start < end && bytes[start] == b'\'' {
            start += 1;
        }
        while end > start && bytes[end - 1] == b'\'' {
            end -= 1;
        }
        if start >= end {
            continue;
        }

        let tok = &bytes[start..end];
        let first_bit = alpha_bit(tok[0]);
        let negated = prev1_negated || prev2_negated;
        let mut matched_affect = false;

        if (POSITIVE_FIRST_MASK & first_bit) != 0 {
            for &(kw, p, a) in POSITIVE_WORDS {
                if tok.eq_ignore_ascii_case(kw.as_bytes()) {
                    if negated {
                        dp -= p * 0.75;
                        da += a.abs() * 0.25;
                        dd -= 0.04;
                    } else {
                        dp += p;
                        da += a;
                        dd += 0.04;
                    }
                    matched_affect = true;
                    break;
                }
            }
        }

        if !matched_affect && (NEGATIVE_FIRST_MASK & first_bit) != 0 {
            for &(kw, p, a, d) in NEGATIVE_WORDS {
                if tok.eq_ignore_ascii_case(kw.as_bytes()) {
                    if negated {
                        dp -= p * 0.35;
                    } else {
                        dp += p;
                        da += a;
                        dd += d;
                    }
                    matched_affect = true;
                    break;
                }
            }
        }

        if check_direction {
            if !has_user_cue
                && (tok.eq_ignore_ascii_case(b"you")
                    || tok.eq_ignore_ascii_case(b"thanks")
                    || tok.eq_ignore_ascii_case(b"thank")
                    || (tok.eq_ignore_ascii_case(b"me") && prev_tok.eq_ignore_ascii_case(b"help")))
            {
                has_user_cue = true;
            }
            if !has_self_cue
                && (tok.eq_ignore_ascii_case(b"my")
                    || (prev_tok.eq_ignore_ascii_case(b"i")
                        && (tok.eq_ignore_ascii_case(b"did") || tok.eq_ignore_ascii_case(b"feel"))))
            {
                has_self_cue = true;
            }
        }

        if !has_memory_cue
            && (((MEMORY_FIRST_MASK & first_bit) != 0
                && SINGLE_MEMORY_CUES
                    .iter()
                    .any(|kw| tok.eq_ignore_ascii_case(kw.as_bytes())))
                || PAIR_MEMORY_CUES.iter().any(|&(first, second)| {
                    tok.eq_ignore_ascii_case(second.as_bytes())
                        && prev_tok.eq_ignore_ascii_case(first.as_bytes())
                }))
        {
            has_memory_cue = true;
        }

        let is_neg = !matched_affect
            && (NEGATION_FIRST_MASK & first_bit) != 0
            && NEGATION_WORDS
                .iter()
                .any(|kw| tok.eq_ignore_ascii_case(kw.as_bytes()));
        prev2_negated = prev1_negated;
        prev1_negated = is_neg;
        prev_tok = tok;
    }

    if has_bang {
        da += 0.08;
    }
    if has_question {
        da += 0.05;
    }

    if check_direction {
        if has_user_cue {
            direction = EmotionDirection::UserDirected;
        } else if has_self_cue {
            direction = EmotionDirection::SelfDirected;
        }
    }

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

    fn reference_map_text_to_affect(text: &str) -> MappedAffect {
        const REF_MEMORY_CUES: &[&str] = &[
            "remember",
            "back then",
            "used to",
            "last time",
            "previously",
            "earlier",
            "nostalgia",
        ];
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
        let has_memory_cue = REF_MEMORY_CUES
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

    #[test]
    fn optimized_mapper_is_bit_identical_to_reference() {
        let cases = [
            "",
            "   ''' ! ? ... ",
            "Thank you, that was awesome and solved it!",
            "I don't feel happy about this broken crash!",
            "NOT very happy, couldn't be more frustrated!!??",
            "Can't really say I am NOT great today",
            "café THANK's 'happy' ''worried''",
            "Help ' me with my issue, I did feel sad earlier",
            "I feel angry, please help me fix it",
            "Remember back then when we used to chat last time?",
            "Previously, nostalgia hit me; neither happy nor sad",
            "RELAXED and CALM 😊 — great job, thanks!",
            "help''me i''did back''then",
            "You shouldn't feel unhappy or disappointed!",
        ];

        for text in cases {
            let actual = map_text_to_affect(text);
            let expected = reference_map_text_to_affect(text);
            assert_eq!(
                actual.delta.pleasure.to_bits(),
                expected.delta.pleasure.to_bits(),
                "{text}"
            );
            assert_eq!(
                actual.delta.arousal.to_bits(),
                expected.delta.arousal.to_bits(),
                "{text}"
            );
            assert_eq!(
                actual.delta.dominance.to_bits(),
                expected.delta.dominance.to_bits(),
                "{text}"
            );
            assert_eq!(actual.direction, expected.direction, "{text}");
            assert_eq!(actual.has_memory_cue, expected.has_memory_cue, "{text}");
        }
    }
}
