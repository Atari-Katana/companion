//! Temporal transition, evidence-lineage, and conflict-record types for MGI.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids::MessageId;

/// Provenance method describing how a durable fact entered memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionMethod {
    /// Directly stated by the user and verified against user message text.
    DirectUserStatement,
    /// Explicit user update or correction superseding an earlier state.
    ExplicitUserCorrection,
    /// Extracted via turn LLM pipeline without verbatim quote verification.
    LlmTurnExtraction,
    /// Written via agent `memory_store` tool.
    AgentMemoryStoreTool,
    /// Ingested from a SHA-256-tracked library document chunk.
    LibraryDocumentIngest,
    /// Promoted via Chain of Verification corroboration.
    VerificationPromoted,
    /// Synthesized by memory summarization.
    ConsolidationSummarize,
    /// Synthesized by memory reflection.
    ConsolidationReflect,
    /// Backfilled from pre-MGI storage without recoverable provenance.
    LegacyBackfill,
}

impl ExtractionMethod {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectUserStatement => "direct_user_statement",
            Self::ExplicitUserCorrection => "explicit_user_correction",
            Self::LlmTurnExtraction => "llm_turn_extraction",
            Self::AgentMemoryStoreTool => "agent_memory_store_tool",
            Self::LibraryDocumentIngest => "library_document_ingest",
            Self::VerificationPromoted => "verification_promoted",
            Self::ConsolidationSummarize => "consolidation_summarize",
            Self::ConsolidationReflect => "consolidation_reflect",
            Self::LegacyBackfill => "legacy_backfill",
        }
    }

    /// Parses a stored extraction method identifier.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "direct_user_statement" => Some(Self::DirectUserStatement),
            "explicit_user_correction" => Some(Self::ExplicitUserCorrection),
            "llm_turn_extraction" => Some(Self::LlmTurnExtraction),
            "agent_memory_store_tool" => Some(Self::AgentMemoryStoreTool),
            "library_document_ingest" => Some(Self::LibraryDocumentIngest),
            "verification_promoted" => Some(Self::VerificationPromoted),
            "consolidation_summarize" => Some(Self::ConsolidationSummarize),
            "consolidation_reflect" => Some(Self::ConsolidationReflect),
            "legacy_backfill" => Some(Self::LegacyBackfill),
            _ => None,
        }
    }
}

/// Origin of the numerical confidence value attached to a memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfidenceSource {
    /// Assigned from a verified explicit user statement.
    UserExplicit,
    /// Assigned following CoVe verification.
    CovVerified,
    /// Assigned from direct library document ingestion.
    DocumentDirect,
    /// Assigned by deterministic grounding rules.
    DeterministicRule,
    /// Self-reported by an extraction LLM (always capped by epistemic ceiling).
    LlmExtractorSelfReport,
    /// Default confidence for unconfirmed agent tool writes.
    AgentToolDefault,
    /// Attenuated from source facts during consolidation synthesis.
    ConsolidationSynthesis,
    /// Conservative heuristic fallback.
    HeuristicDefault,
    /// Legacy unverified memory prior to MGI provenance tracking.
    LegacyUnrated,
}

impl ConfidenceSource {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserExplicit => "user_explicit",
            Self::CovVerified => "cov_verified",
            Self::DocumentDirect => "document_direct",
            Self::DeterministicRule => "deterministic_rule",
            Self::LlmExtractorSelfReport => "llm_extractor_self_report",
            Self::AgentToolDefault => "agent_tool_default",
            Self::ConsolidationSynthesis => "consolidation_synthesis",
            Self::HeuristicDefault => "heuristic_default",
            Self::LegacyUnrated => "legacy_unrated",
        }
    }

    /// Parses a stored confidence source identifier.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "user_explicit" => Some(Self::UserExplicit),
            "cov_verified" => Some(Self::CovVerified),
            "document_direct" => Some(Self::DocumentDirect),
            "deterministic_rule" => Some(Self::DeterministicRule),
            "llm_extractor_self_report" => Some(Self::LlmExtractorSelfReport),
            "agent_tool_default" => Some(Self::AgentToolDefault),
            "consolidation_synthesis" => Some(Self::ConsolidationSynthesis),
            "heuristic_default" => Some(Self::HeuristicDefault),
            "legacy_unrated" => Some(Self::LegacyUnrated),
            _ => None,
        }
    }
}

/// World-state temporal applicability shape, orthogonal to [`crate::EpistemicStatus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TemporalValidityKind {
    /// Persistent attribute or invariant unless retracted.
    Timeless,
    /// Active until explicitly superseded by a newer update.
    #[default]
    CurrentUntilSuperseded,
    /// Holds over a bounded time window.
    BoundedInterval,
    /// Event anchored at a specific point in time.
    PointInTime,
}

impl TemporalValidityKind {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timeless => "timeless",
            Self::CurrentUntilSuperseded => "current_until_superseded",
            Self::BoundedInterval => "bounded_interval",
            Self::PointInTime => "point_in_time",
        }
    }

    /// Parses a stored temporal validity kind.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "timeless" => Some(Self::Timeless),
            "current_until_superseded" => Some(Self::CurrentUntilSuperseded),
            "bounded_interval" => Some(Self::BoundedInterval),
            "point_in_time" => Some(Self::PointInTime),
            _ => None,
        }
    }
}

/// Kind of temporal or lifecycle transition recorded between memory facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTransitionKind {
    /// Initial fact creation.
    Created,
    /// Newer state superseded an older fact.
    Supersede,
    /// Refined or narrowed an earlier claim.
    Refine,
    /// Deduplication merged an equivalent duplicate into a surviving fact.
    DedupMerge,
    /// Explicit conflict resolution chose a winning state.
    ContradictResolve,
    /// Explicit user or rollback retraction.
    Retract,
    /// Archived via monotonic confidence decay.
    ArchiveDecay,
    /// Reinstated from archive.
    Reinstate,
    /// Upgraded after independent verification.
    VerifyUpgrade,
}

impl MemoryTransitionKind {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Supersede => "supersede",
            Self::Refine => "refine",
            Self::DedupMerge => "dedup_merge",
            Self::ContradictResolve => "contradict_resolve",
            Self::Retract => "retract",
            Self::ArchiveDecay => "archive_decay",
            Self::Reinstate => "reinstate",
            Self::VerifyUpgrade => "verify_upgrade",
        }
    }

    /// Parses a stored transition kind string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "created" => Some(Self::Created),
            "supersede" => Some(Self::Supersede),
            "refine" => Some(Self::Refine),
            "dedup_merge" => Some(Self::DedupMerge),
            "contradict_resolve" => Some(Self::ContradictResolve),
            "retract" => Some(Self::Retract),
            "archive_decay" => Some(Self::ArchiveDecay),
            "reinstate" => Some(Self::Reinstate),
            "verify_upgrade" => Some(Self::VerifyUpgrade),
            _ => None,
        }
    }
}

/// Persistent audit entry in `memory_transitions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryTransitionRecord {
    /// Unique transition identifier.
    pub id: Uuid,
    /// Partition scope key (`companion:<persona_id>` or `companion:library`).
    pub scope_key: String,
    /// Previous fact identifier, if any.
    pub from_fact_id: Option<Uuid>,
    /// Target/new fact identifier, if any.
    pub to_fact_id: Option<Uuid>,
    /// Transition classification.
    pub transition_kind: MemoryTransitionKind,
    /// World-state timestamp when the transition took effect.
    pub effective_at: DateTime<Utc>,
    /// Wall-clock timestamp when the transition was recorded.
    pub recorded_at: DateTime<Utc>,
    /// Subsystem or user actor string.
    pub actor: String,
    /// Human-readable reason for the transition.
    pub reason: String,
    /// Optional originating message ID.
    pub evidence_message_id: Option<MessageId>,
    /// Optional resolved conflict ID.
    pub conflict_id: Option<Uuid>,
    /// Optional JSON metadata string.
    pub metadata_json: String,
}

/// Lineage relation connecting a derived or merged fact to its source facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEvidenceRelation {
    /// Summary derived from source conversation facts.
    Summarizes,
    /// Reflection/insight inferred from source facts.
    InfersFrom,
    /// Equivalent duplicate merged into surviving fact.
    DedupMerged,
    /// Independent corroboration link.
    Corroborates,
}

impl MemoryEvidenceRelation {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Summarizes => "summarizes",
            Self::InfersFrom => "infers_from",
            Self::DedupMerged => "dedup_merged",
            Self::Corroborates => "corroborates",
        }
    }

    /// Parses a stored evidence relation string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "summarizes" => Some(Self::Summarizes),
            "infers_from" => Some(Self::InfersFrom),
            "dedup_merged" => Some(Self::DedupMerged),
            "corroborates" => Some(Self::Corroborates),
            _ => None,
        }
    }
}

/// Persistent N:1 lineage row in `memory_evidence_links`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEvidenceLink {
    /// Derived or surviving fact ID.
    pub derived_fact_id: Uuid,
    /// Underlying source fact ID.
    pub source_fact_id: Uuid,
    /// Partition scope key.
    pub scope_key: String,
    /// Lineage relation kind.
    pub relation: MemoryEvidenceRelation,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Classification of an unresolved or resolved conflict between two facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    /// Mutually exclusive assertions about the same subject/attribute.
    DirectContradiction,
    /// Overlapping temporal windows with inconsistent states.
    TemporalOverlap,
    /// Conflicting numeric or attribute values without explicit update framing.
    ValueDrift,
    /// Disagreement between distinct sources.
    SourceDisagreement,
}

impl ConflictKind {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectContradiction => "direct_contradiction",
            Self::TemporalOverlap => "temporal_overlap",
            Self::ValueDrift => "value_drift",
            Self::SourceDisagreement => "source_disagreement",
        }
    }

    /// Parses a stored conflict kind string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "direct_contradiction" => Some(Self::DirectContradiction),
            "temporal_overlap" => Some(Self::TemporalOverlap),
            "value_drift" => Some(Self::ValueDrift),
            "source_disagreement" => Some(Self::SourceDisagreement),
            _ => None,
        }
    }
}

/// Resolution lifecycle status of a [`MemoryConflictRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStatus {
    /// Unresolved conflict surfaced for clarification or qualification.
    Open,
    /// Resolved by keeping `fact_a_id`.
    ResolvedKeepA,
    /// Resolved by keeping `fact_b_id`.
    ResolvedKeepB,
    /// Resolved by merging both into a newer fact.
    ResolvedMerged,
    /// Resolved by invalidating both facts.
    ResolvedBothInvalid,
    /// Dismissed as non-conflicting or obsolete.
    Dismissed,
}

impl ConflictStatus {
    /// Canonical lowercase storage string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::ResolvedKeepA => "resolved_keep_a",
            Self::ResolvedKeepB => "resolved_keep_b",
            Self::ResolvedMerged => "resolved_merged",
            Self::ResolvedBothInvalid => "resolved_both_invalid",
            Self::Dismissed => "dismissed",
        }
    }

    /// Parses a stored conflict status string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Some(Self::Open),
            "resolved_keep_a" => Some(Self::ResolvedKeepA),
            "resolved_keep_b" => Some(Self::ResolvedKeepB),
            "resolved_merged" => Some(Self::ResolvedMerged),
            "resolved_both_invalid" => Some(Self::ResolvedBothInvalid),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }
}

/// Persistent conflict record in `memory_conflicts` (`fact_a_id < fact_b_id` canonicalized).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryConflictRecord {
    /// Unique conflict identifier.
    pub id: Uuid,
    /// Partition scope key.
    pub scope_key: String,
    /// Lexicographically smaller fact UUID.
    pub fact_a_id: Uuid,
    /// Lexicographically larger fact UUID.
    pub fact_b_id: Uuid,
    /// Conflict classification.
    pub conflict_kind: ConflictKind,
    /// Resolution status.
    pub status: ConflictStatus,
    /// Optional similarity score between the two facts.
    pub similarity_score: Option<f32>,
    /// Detector name (`deterministic_temporal`, `llm_conflict`, etc.).
    pub detector: String,
    /// Explanation of the conflict.
    pub reason: String,
    /// Winning fact ID once resolved, if any.
    pub winning_fact_id: Option<Uuid>,
    /// Optional resolution note.
    pub resolution_note: Option<String>,
    /// Detection timestamp.
    pub detected_at: DateTime<Utc>,
    /// Resolution timestamp, if resolved.
    pub resolved_at: Option<DateTime<Utc>>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}
