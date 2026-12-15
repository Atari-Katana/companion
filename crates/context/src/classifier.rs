//! Deterministic 7-category contextual persistence classifier (zero LLM dependency).
//!
//! 1. Responsibility: Categorizes conversational inputs into 7 explicit retention/routing classes.
//! 2. Why it exists: Routes durable truths to Engram while keeping filler and transient context out of long-term store.
//! 3. Architectural boundaries: Pure CPU heuristic tier; optional LLM disambiguation lives in `llm_tier.rs`.
//! 4. Dependencies: `serde`, `tracing`.
//! 5. Relationships: Tested independently of LLMs; consumed by `crates/app` and `llm_tier.rs`.

use serde::{Deserialize, Serialize};

/// Explicit 7-category contextual persistence taxonomy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistenceCategory {
    /// 1. Stable user preferences, identity facts, technical stack, standing truths.
    LongTermSemantic,
    /// 2. Notable events, milestones, decisions made, lived experiences.
    EpisodicMemory,
    /// 3. Interpersonal dynamics, shared callbacks, tone feedback, trust cues.
    RelationshipHistory,
    /// 4. Current-session clarifications, transient examples, rolling constraints.
    TemporaryContext,
    /// 5. Active multi-step debugging, implementation, or research goals.
    ActiveTaskContext,
    /// 6. System alerts, active Attention Beacons, imminent schedule deadlines.
    AlwaysInjectedOperational,
    /// 7. Filler, greetings, short acknowledgements, cancelled fragments (never persisted to Engram).
    Ephemeral,
}

/// Destination subsystem determined from [`PersistenceCategory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistenceTarget {
    /// Extract and store in `jamjet-engram` (permanent/long-term or episodic tier).
    EngramDurable,
    /// Store in Engram working memory + active conversation window.
    WorkingTaskWindow,
    /// Keep only in the rolling SQLite conversational window (skip Engram extraction).
    RollingWindowOnly,
    /// Recomputed live every turn inside `[OPERATIONAL CONTEXT]`; never duplicated to Engram.
    OperationalBlock,
    /// Do not extract or embed into memory.
    DoNotPersistMemory,
}

/// Output of [`PersistenceClassifier::classify`].
#[derive(Debug, Clone, PartialEq)]
pub struct ClassificationDecision {
    /// Assigned persistence taxonomy category.
    pub category: PersistenceCategory,
    /// Recommended storage routing target.
    pub target: PersistenceTarget,
    /// Deterministic confidence score in `[0.0, 1.0]`.
    pub confidence: f32,
    /// True when confidence falls below the `0.65` certainty threshold.
    pub uncertain: bool,
    /// Static human-readable rule explanation.
    pub rationale: &'static str,
}

impl PersistenceCategory {
    /// Returns the canonical routing target for this category.
    #[must_use]
    pub const fn default_target(self) -> PersistenceTarget {
        match self {
            Self::LongTermSemantic | Self::EpisodicMemory | Self::RelationshipHistory => {
                PersistenceTarget::EngramDurable
            }
            Self::TemporaryContext => PersistenceTarget::RollingWindowOnly,
            Self::ActiveTaskContext => PersistenceTarget::WorkingTaskWindow,
            Self::AlwaysInjectedOperational => PersistenceTarget::OperationalBlock,
            Self::Ephemeral => PersistenceTarget::DoNotPersistMemory,
        }
    }

    /// Returns true if Engram fact extraction should run for turns in this category.
    #[must_use]
    pub const fn should_extract_to_engram(self) -> bool {
        matches!(
            self,
            Self::LongTermSemantic
                | Self::EpisodicMemory
                | Self::RelationshipHistory
                | Self::ActiveTaskContext
        )
    }
}

/// Deterministic, zero-LLM rule & heuristic classifier for turn persistence routing.
#[derive(Debug, Clone, Default)]
pub struct PersistenceClassifier;

impl PersistenceClassifier {
    /// Classifies `text` deterministically without invoking any external model.
    #[must_use]
    pub fn classify(&self, text: &str) -> ClassificationDecision {
        let trimmed = text.trim();
        let lower = trimmed.to_ascii_lowercase();
        let word_count = trimmed.split_whitespace().count();

        let decision = classify_rules(trimmed, &lower, word_count);
        if decision.uncertain {
            tracing::debug!(
                category = ?decision.category,
                confidence = decision.confidence,
                rationale = decision.rationale,
                "Persistence classification uncertain"
            );
        }
        decision
    }
}

fn classify_rules(trimmed: &str, lower: &str, word_count: usize) -> ClassificationDecision {
    if trimmed.is_empty() || is_ephemeral_utterance(lower, word_count) {
        return make_decision(
            PersistenceCategory::Ephemeral,
            0.92,
            "greeting or short acknowledgement filler",
        );
    }

    if contains_any(
        lower,
        &[
            "thank you for",
            "remember how we",
            "between us",
            "i appreciate how",
            "our conversation style",
            "tone preference",
            "speak to me",
            "be warmer",
            "be more direct",
        ],
    ) {
        return make_decision(
            PersistenceCategory::RelationshipHistory,
            0.84,
            "interpersonal dynamic, tone preference, or shared rapport cue",
        );
    }

    if contains_any(
        lower,
        &[
            "my name is",
            "i prefer",
            "always use",
            "never use",
            "i work on",
            "i live in",
            "my favorite",
            "i am allergic",
            "my primary",
            "remember that i",
        ],
    ) {
        return make_decision(
            PersistenceCategory::LongTermSemantic,
            0.88,
            "durable identity, preference, or standing truth marker",
        );
    }

    if contains_any(
        lower,
        &[
            "[active attention beacons]",
            "quiet hours",
            "focus mode",
            "upcoming deadline",
            "engine health",
            "beacon alert",
            "system notice:",
        ],
    ) {
        return make_decision(
            PersistenceCategory::AlwaysInjectedOperational,
            0.90,
            "live operational alert or beacon directive",
        );
    }

    if contains_any(
        lower,
        &[
            "yesterday",
            "last week",
            "last month",
            "earlier today we decided",
            "we shipped",
            "we completed",
            "on monday",
            "at the meeting",
        ],
    ) {
        return make_decision(
            PersistenceCategory::EpisodicMemory,
            0.80,
            "timestamped event, milestone, or past decision",
        );
    }

    if contains_any(
        lower,
        &[
            "right now",
            "fix this error",
            "debug this",
            "compile error",
            "step 2",
            "currently working on",
            "implement this",
            "let's refactor",
            "in this codebase",
        ],
    ) {
        return make_decision(
            PersistenceCategory::ActiveTaskContext,
            0.78,
            "active multi-step problem or engineering task marker",
        );
    }

    // Unmatched conversational turns (including >=12-word biographical or nuanced prompts)
    // stay in TemporaryContext by default but are flagged uncertain for optional Tier-2 review.
    let (confidence, rationale) = if word_count >= 12 {
        (0.58, "unmatched substantive conversational turn")
    } else {
        (0.55, "ambiguous short conversational prompt")
    };
    make_decision(PersistenceCategory::TemporaryContext, confidence, rationale)
}

fn make_decision(
    category: PersistenceCategory,
    confidence: f32,
    rationale: &'static str,
) -> ClassificationDecision {
    let thresh = companion_core::tuning::current_tuning()
        .context
        .classifier_uncertainty_threshold as f32;
    ClassificationDecision {
        category,
        target: category.default_target(),
        confidence,
        uncertain: confidence < thresh,
        rationale,
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

fn is_ephemeral_utterance(lower: &str, word_count: usize) -> bool {
    const FILLERS: &[&str] = &[
        "ok",
        "okay",
        "k",
        "thanks",
        "thank you",
        "thx",
        "lol",
        "haha",
        "nice",
        "cool",
        "hi",
        "hello",
        "hey",
        "bye",
        "got it",
        "sounds good",
        "sure",
        "yes",
        "no",
        "yep",
        "nope",
    ];
    if word_count <= 3 {
        let stripped = lower.trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace());
        return FILLERS.contains(&stripped);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{PersistenceCategory, PersistenceClassifier, PersistenceTarget};

    #[test]
    fn classifies_all_seven_categories_deterministically_without_llm() {
        let clf = PersistenceClassifier;

        let semantic = clf.classify("My name is David and I prefer concise Rust answers.");
        assert_eq!(semantic.category, PersistenceCategory::LongTermSemantic);
        assert_eq!(semantic.target, PersistenceTarget::EngramDurable);
        assert!(!semantic.uncertain);

        let episodic = clf.classify("Yesterday we shipped Phase 2 and verified memory isolation.");
        assert_eq!(episodic.category, PersistenceCategory::EpisodicMemory);

        let relationship = clf.classify("Thank you for being patient; please speak to me warmly.");
        assert_eq!(
            relationship.category,
            PersistenceCategory::RelationshipHistory
        );

        let temporary = clf.classify(
            "Could you compare those two sorting algorithms for our current example in detail?",
        );
        assert_eq!(temporary.category, PersistenceCategory::TemporaryContext);
        assert_eq!(temporary.target, PersistenceTarget::RollingWindowOnly);

        let active_task = clf.classify("Right now let's debug this compile error in runtime.rs.");
        assert_eq!(active_task.category, PersistenceCategory::ActiveTaskContext);
        assert_eq!(active_task.target, PersistenceTarget::WorkingTaskWindow);

        let operational = clf.classify("[ACTIVE ATTENTION BEACONS] Deadline in 10 minutes.");
        assert_eq!(
            operational.category,
            PersistenceCategory::AlwaysInjectedOperational
        );
        assert_eq!(operational.target, PersistenceTarget::OperationalBlock);

        let ephemeral = clf.classify("thanks!");
        assert_eq!(ephemeral.category, PersistenceCategory::Ephemeral);
        assert_eq!(ephemeral.target, PersistenceTarget::DoNotPersistMemory);
        assert!(!ephemeral.category.should_extract_to_engram());

        let ambiguous = clf.classify("Explain Vulkan swapchains.");
        assert!(ambiguous.uncertain);
    }
}
