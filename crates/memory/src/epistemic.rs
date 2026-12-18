//! Grounded fact representation and deterministic clause-level epistemic validation.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, ConversationId, EPISTEMIC_SCHEMA_VERSION, EpistemicStatus,
    ExtractionMethod, MemoryProvenanceRecord, MessageId, PersonaId, TemporalValidityKind,
};
use engram::{Fact, FactId};
use serde::{Deserialize, Serialize};

/// A retrieved or persisted Engram [`Fact`] paired with its authoritative provenance record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundedFact {
    /// Underlying Engram fact payload.
    pub fact: Fact,
    /// Companion-owned epistemic classification and source provenance.
    pub provenance: MemoryProvenanceRecord,
}

/// Originating conversational context passed into post-turn epistemic extraction.
#[derive(Debug, Clone)]
pub struct ExtractionTurnContext {
    /// Originating conversation identifier, if known.
    pub conversation_id: Option<ConversationId>,
    /// Originating user message identifier, if known.
    pub user_message_id: Option<MessageId>,
    /// Paired assistant message identifier, if known.
    pub assistant_message_id: Option<MessageId>,
    /// Owning persona identifier.
    pub persona_id: PersonaId,
    /// Timestamp when the user utterance occurred.
    pub user_timestamp: DateTime<Utc>,
    /// Persistence classification label from the router, if available.
    pub persistence_category: Option<String>,
    /// Extraction model identifier, if configured.
    pub model_id: Option<String>,
}

/// Output of deterministic clause-level grounding against user vs assistant text.
#[derive(Debug, Clone, PartialEq)]
pub struct ClauseGroundingResult {
    /// Whether the extracted claim is sufficiently grounded to persist.
    pub accept: bool,
    /// Assigned epistemic status after deterministic checks.
    pub epistemic_status: EpistemicStatus,
    /// Assigned authority tier.
    pub authority_tier: AuthorityTier,
    /// Assigned extraction method.
    pub extraction_method: ExtractionMethod,
    /// Assigned confidence source.
    pub confidence_source: ConfidenceSource,
    /// Clamped confidence score in `[0.0, status.confidence_ceiling()]`.
    pub confidence: f32,
    /// Verified enclosing user clause or quote, if grounded in `user_text`.
    pub source_quote_or_ref: Option<String>,
    /// True when the grounding user clause uses explicit update/correction framing.
    pub is_explicit_update: bool,
}

const HYPOTHETICAL_CUES: &[&str] = &[
    "suppose ",
    "what if",
    "imagine ",
    "pretend ",
    "hypothetically",
    "say that ",
    "let's say ",
    "lets say ",
    "if we ",
    "if i ",
    "in theory",
    "for the sake of argument",
];

const HEDGING_CUES: &[&str] = &["maybe ", "perhaps ", "probably ", "might ", "could be "];

const QUESTION_PREFIXES: &[&str] = &[
    "did i ",
    "do i ",
    "have i ",
    "was i ",
    "were we ",
    "am i ",
    "what ",
    "when ",
    "where ",
    "who ",
    "why ",
    "how ",
    "is it ",
    "are there ",
    "can you confirm ",
    "could you confirm ",
    "tell me ",
    "describe ",
    "list ",
    "show me ",
    "explain ",
];

const UPDATE_CUES: &[&str] = &[
    "instead of",
    "now has",
    "now is",
    "now have",
    "was expanded",
    "rebuilt",
    "updated to",
    "update:",
    "changed from",
    "no longer",
    "moved to",
    "switched to",
    "renamed to",
    "actually",
    "correction:",
    "replaced",
];

const NEGATION_WORDS: &[&str] = &[
    "not", "never", "no", "dont", "don't", "doesnt", "doesn't", "didnt", "didn't", "isnt", "isn't",
    "arent", "aren't", "wasnt", "wasn't", "werent", "weren't", "wont", "won't", "cant", "can't",
    "cannot", "neither", "nor", "without",
];

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "about", "there", "their", "they",
    "have", "has", "had", "was", "were", "are", "been", "being", "you", "your", "user", "its",
    "it's", "very", "just", "only", "also",
];

/// Evaluates whether an extracted fact is genuinely grounded in `user_text` rather than
/// assistant speculation, hypotheticals, questions, or inverted negations.
#[must_use]
pub fn classify_clause_grounding(
    user_text: &str,
    assistant_text: &str,
    fact_text: &str,
    source_quote: Option<&str>,
    llm_epistemic: Option<&str>,
    llm_speaker: Option<&str>,
    llm_confidence: f32,
) -> ClauseGroundingResult {
    let reject = ClauseGroundingResult {
        accept: false,
        epistemic_status: EpistemicStatus::Unknown,
        authority_tier: AuthorityTier::Unknown,
        extraction_method: ExtractionMethod::LlmTurnExtraction,
        confidence_source: ConfidenceSource::HeuristicDefault,
        confidence: 0.0,
        source_quote_or_ref: None,
        is_explicit_update: false,
    };

    let clean_fact = fact_text.trim();
    if clean_fact.is_empty() {
        return reject;
    }
    if llm_speaker.is_some_and(|s| s.trim().eq_ignore_ascii_case("assistant"))
        && find_matching_user_clause(user_text, assistant_text, clean_fact, source_quote).is_none()
    {
        return reject;
    }

    let fact_tokens = content_tokens(clean_fact);
    let user_tokens = content_tokens(user_text);
    let asst_tokens = content_tokens(assistant_text);

    // Reject claims that match assistant_text much more strongly or contain key tokens introduced
    // exclusively by assistant_text with zero user overlap.
    let matched_clause =
        find_matching_user_clause(user_text, assistant_text, clean_fact, source_quote);
    let Some(clause) = matched_clause else {
        return reject;
    };

    let user_overlap = fact_tokens
        .iter()
        .filter(|t| user_tokens.contains(*t))
        .count();
    let asst_only_tokens: Vec<&String> = fact_tokens
        .iter()
        .filter(|t| !user_tokens.contains(*t) && asst_tokens.contains(*t))
        .collect();
    let asst_only_digit_or_proper = asst_only_tokens
        .iter()
        .any(|t| t.chars().all(|c| c.is_ascii_digit()) || is_capitalized_word_in(clean_fact, t));
    if user_overlap == 0 || asst_only_tokens.len() > user_overlap || asst_only_digit_or_proper {
        return reject;
    }

    let clause_lower = clause.to_ascii_lowercase();
    let user_lower = user_text.to_ascii_lowercase();
    let trimmed_clause = clause_lower.trim();
    let is_question = trimmed_clause.ends_with('?')
        || QUESTION_PREFIXES
            .iter()
            .any(|p| trimmed_clause.starts_with(p));
    if is_question && !asst_only_tokens.is_empty() {
        return reject;
    }
    let is_update = UPDATE_CUES.iter().any(|c| clause_lower.contains(c));

    // Check polarity consistency unless explicit replacement framing anchors the positive update.
    let clause_neg = has_negation(&clause_lower);
    let fact_neg = has_negation(&clean_fact.to_ascii_lowercase());
    let has_replacement_framing = is_update
        && [
            "now ",
            "instead of",
            "changed",
            "switched",
            "replaced",
            "updated",
            "moved to",
            "renamed to",
        ]
        .iter()
        .any(|m| clause_lower.contains(m) || user_lower.contains(m));
    if clause_neg && !fact_neg && !has_replacement_framing {
        return reject;
    }

    let base_conf = if llm_confidence.is_finite() {
        llm_confidence.clamp(0.0, 1.0)
    } else {
        0.5
    };

    let is_hypo = HYPOTHETICAL_CUES.iter().any(|c| clause_lower.contains(c))
        || llm_epistemic.is_some_and(|e| e.trim().eq_ignore_ascii_case("hypothetical"));
    if is_question || is_hypo {
        return ClauseGroundingResult {
            accept: true,
            epistemic_status: EpistemicStatus::Hypothetical,
            authority_tier: AuthorityTier::HypotheticalSpeculative,
            extraction_method: ExtractionMethod::LlmTurnExtraction,
            confidence_source: ConfidenceSource::DeterministicRule,
            confidence: base_conf.min(EpistemicStatus::Hypothetical.confidence_ceiling()),
            source_quote_or_ref: Some(clause),
            is_explicit_update: false,
        };
    }

    let is_hedged = HEDGING_CUES.iter().any(|c| clause_lower.contains(c))
        || llm_epistemic.is_some_and(|e| e.trim().eq_ignore_ascii_case("inferred"));
    if is_hedged {
        return ClauseGroundingResult {
            accept: true,
            epistemic_status: EpistemicStatus::Inferred,
            authority_tier: AuthorityTier::ModelInferred,
            extraction_method: ExtractionMethod::LlmTurnExtraction,
            confidence_source: ConfidenceSource::LlmExtractorSelfReport,
            confidence: base_conf.min(EpistemicStatus::Inferred.confidence_ceiling()),
            source_quote_or_ref: Some(clause),
            is_explicit_update: false,
        };
    }

    let method = if is_update {
        ExtractionMethod::ExplicitUserCorrection
    } else {
        ExtractionMethod::DirectUserStatement
    };

    ClauseGroundingResult {
        accept: true,
        epistemic_status: EpistemicStatus::Explicit,
        authority_tier: AuthorityTier::UserExplicit,
        extraction_method: method,
        confidence_source: ConfidenceSource::UserExplicit,
        confidence: base_conf.clamp(0.85, 1.0),
        source_quote_or_ref: Some(clause),
        is_explicit_update: is_update,
    }
}

fn split_clauses(text: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if matches!(ch, '.' | '!' | '?' | '\n' | ';') {
            let end = idx + ch.len_utf8();
            let slice = text[start..end].trim();
            if !slice.is_empty() {
                clauses.push(slice.to_owned());
            }
            start = end;
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        clauses.push(tail.to_owned());
    }
    clauses
}

fn normalize_space_lower(s: &str) -> String {
    s.split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn find_matching_user_clause(
    user_text: &str,
    assistant_text: &str,
    fact_text: &str,
    source_quote: Option<&str>,
) -> Option<String> {
    let clauses = split_clauses(user_text);
    if clauses.is_empty() {
        return None;
    }
    if let Some(quote) = source_quote.map(str::trim).filter(|q| !q.is_empty()) {
        let q_norm = normalize_space_lower(quote);
        for c in &clauses {
            if normalize_space_lower(c).contains(&q_norm) {
                return Some(c.clone());
            }
        }
        if normalize_space_lower(user_text).contains(&q_norm) {
            // Preserve any leading enclosing hypothetical/question clause when quote spans clauses.
            return Some(user_text.trim().to_owned());
        }
        if !assistant_text.trim().is_empty()
            && normalize_space_lower(assistant_text).contains(&q_norm)
        {
            return None;
        }
    }

    let fact_tokens = content_tokens(fact_text);
    if fact_tokens.is_empty() {
        return None;
    }
    let mut best: Option<(usize, usize, String)> = None;
    for c in clauses {
        let c_tokens = content_tokens(&c);
        let hits = fact_tokens.iter().filter(|t| c_tokens.contains(*t)).count();
        if hits == 0 {
            continue;
        }
        let min_needed = if fact_tokens.len() <= 2 { 1 } else { 2 };
        if hits >= min_needed && (hits * 100 >= fact_tokens.len() * 35) {
            let replace = best.as_ref().is_none_or(|(b_hits, _, _)| hits > *b_hits);
            if replace {
                best = Some((hits, c_tokens.len(), c));
            }
        }
    }
    best.map(|(_, _, c)| c)
}

pub(crate) fn content_tokens(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| {
            !w.is_empty()
                && !STOPWORDS.contains(&w.as_str())
                && (w.chars().all(|c| c.is_ascii_digit()) || w.len() >= 3)
        })
        .collect()
}

fn is_capitalized_word_in(haystack: &str, lower_tok: &str) -> bool {
    haystack.split(|c: char| !c.is_alphanumeric()).any(|raw| {
        let mut chars = raw.chars();
        chars.next().is_some_and(char::is_uppercase) && raw.eq_ignore_ascii_case(lower_tok)
    })
}

pub(crate) fn has_negation(lower_text: &str) -> bool {
    lower_text
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .any(|tok| NEGATION_WORDS.contains(&tok))
}

pub(crate) fn provenance_for_source(
    persona_id: Option<PersonaId>,
    text: &str,
    source: Option<&str>,
    fact_id: FactId,
    ts: DateTime<Utc>,
) -> MemoryProvenanceRecord {
    let src = source.map(str::trim).unwrap_or("");
    if src.starts_with("library:") {
        return MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id,
            epistemic_status: EpistemicStatus::Verified,
            authority_tier: AuthorityTier::VerifiedEvidence,
            confidence: Some(0.95),
            base_confidence: 0.95,
            confidence_source: ConfidenceSource::DocumentDirect,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: None,
            source_timestamp: Some(ts),
            source_quote_or_ref: Some(src.to_owned()),
            extracted_at: ts,
            extraction_method: ExtractionMethod::LibraryDocumentIngest,
            supporting_evidence_ids: vec![src.to_owned()],
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
    }
    if src == "agent_tool:memory_store" {
        return MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id,
            epistemic_status: EpistemicStatus::Inferred,
            authority_tier: AuthorityTier::AgentToolAsserted,
            confidence: Some(0.65),
            base_confidence: 0.65,
            confidence_source: ConfidenceSource::AgentToolDefault,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: persona_id,
            source_timestamp: Some(ts),
            source_quote_or_ref: Some(src.to_owned()),
            extracted_at: ts,
            extraction_method: ExtractionMethod::AgentMemoryStoreTool,
            supporting_evidence_ids: Vec::new(),
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
    }
    if src.starts_with("turn:") || src.starts_with("user:") {
        return MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id,
            epistemic_status: EpistemicStatus::Explicit,
            authority_tier: AuthorityTier::UserExplicit,
            confidence: Some(0.95),
            base_confidence: 0.95,
            confidence_source: ConfidenceSource::UserExplicit,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: persona_id,
            source_timestamp: Some(ts),
            source_quote_or_ref: Some(text.to_owned()),
            extracted_at: ts,
            extraction_method: ExtractionMethod::DirectUserStatement,
            supporting_evidence_ids: Vec::new(),
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
    }
    MemoryProvenanceRecord::legacy_unverified(
        fact_id,
        persona_id,
        source.map(str::to_owned),
        None,
        ts,
    )
}
