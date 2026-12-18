//! Typed epistemic reliability, source provenance, temporal transition, and conflict contracts.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::epistemic_history::{ConfidenceSource, ExtractionMethod, TemporalValidityKind};
use crate::ids::{ConversationId, MessageId, PersonaId};

/// Current schema version for serialized [`MemoryProvenanceRecord`] envelopes.
pub const EPISTEMIC_SCHEMA_VERSION: u32 = 1;

/// Key used to mirror [`MemoryProvenanceRecord`] inside `engram::Fact::metadata`.
pub const EPISTEMIC_METADATA_KEY: &str = "companion_epistemic";

/// Maximum UTF-8 character length retained for `source_quote_or_ref`.
pub const MAX_SOURCE_QUOTE_CHARS: usize = 512;

fn default_schema_version() -> u32 {
    EPISTEMIC_SCHEMA_VERSION
}

fn default_base_confidence() -> f32 {
    0.5
}

/// Epistemic grounding classification, strictly orthogonal to the 7 persistence categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicStatus {
    /// Directly supported by a verified non-hypothetical original user statement.
    Explicit,
    /// Independently corroborated by reliable evidence (library hash, CoVe, tool/app state).
    Verified,
    /// Derived through interpretation, extraction inference, or consolidation synthesis.
    Inferred,
    /// Conditional, counterfactual, interrogative, or speculative possibility.
    Hypothetical,
    /// Insufficient evidence or unrecoverable legacy provenance.
    Unknown,
}

impl EpistemicStatus {
    /// Canonical lowercase storage representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Verified => "verified",
            Self::Inferred => "inferred",
            Self::Hypothetical => "hypothetical",
            Self::Unknown => "unknown",
        }
    }

    /// Parses a canonical epistemic status string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "explicit" => Some(Self::Explicit),
            "verified" => Some(Self::Verified),
            "inferred" => Some(Self::Inferred),
            "hypothetical" => Some(Self::Hypothetical),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }

    /// Hard upper confidence bound allowed for this epistemic classification.
    #[must_use]
    pub const fn confidence_ceiling(self) -> f32 {
        match self {
            Self::Explicit => 1.0,
            Self::Verified => 0.98,
            Self::Inferred => 0.75,
            Self::Hypothetical => 0.45,
            Self::Unknown => 0.50,
        }
    }

    /// Whether a memory with this status may promote to the durable `Knowledge` tier.
    #[must_use]
    pub const fn may_promote_to_knowledge(self) -> bool {
        matches!(self, Self::Explicit | Self::Verified)
    }

    /// Whether this status is authoritative enough to substantiate CoVe verification claims.
    #[must_use]
    pub const fn is_authoritative_for_verification(self) -> bool {
        matches!(self, Self::Explicit | Self::Verified)
    }
}

/// Ordered source authority rank used to prevent lower-trust claims from overriding higher truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorityTier {
    /// Unclassified or corrupt fallback.
    Unknown = 0,
    /// Pre-MGI legacy memory without recoverable provenance.
    LegacyUnverified = 5,
    /// Speculative or conditional hypothesis.
    HypotheticalSpeculative = 10,
    /// Model-derived inference or consolidation synthesis.
    ModelInferred = 20,
    /// Agent tool assertion lacking direct user-quote verification.
    AgentToolAsserted = 25,
    /// Independently verified evidence (ingested library hash, CoVe, deterministic state).
    VerifiedEvidence = 40,
    /// Direct explicit user statement or correction grounded in a user message.
    UserExplicit = 50,
}

impl AuthorityTier {
    /// Numeric authority rank for SQLite persistence and comparisons.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self as i64
    }

    /// Restores an [`AuthorityTier`] from its stored numeric rank.
    #[must_use]
    pub const fn from_i64(v: i64) -> Self {
        match v {
            5 => Self::LegacyUnverified,
            10 => Self::HypotheticalSpeculative,
            20 => Self::ModelInferred,
            25 => Self::AgentToolAsserted,
            40 => Self::VerifiedEvidence,
            50 => Self::UserExplicit,
            _ => Self::Unknown,
        }
    }
}

/// Typed source provenance and epistemic authority record for a memory fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryProvenanceRecord {
    /// Record schema version.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Identifier of the Engram fact this record describes.
    pub fact_id: Uuid,
    /// Epistemic grounding classification.
    pub epistemic_status: EpistemicStatus,
    /// Ordered source authority tier.
    pub authority_tier: AuthorityTier,
    /// Current confidence after any monotonic attenuation, bounded by epistemic ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
    /// Immutable initial confidence baseline used for non-compounding decay.
    #[serde(default = "default_base_confidence")]
    pub base_confidence: f32,
    /// How `confidence` was derived.
    pub confidence_source: ConfidenceSource,
    /// Originating conversation, when recorded from live chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_conversation_id: Option<ConversationId>,
    /// Originating message, when recorded from live chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<MessageId>,
    /// Owning persona, or `None` for shared library scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_persona_id: Option<PersonaId>,
    /// Timestamp of the original source utterance or document, never fabricated for legacy rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_timestamp: Option<DateTime<Utc>>,
    /// Verbatim source quote or canonical reference (`library:...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_quote_or_ref: Option<String>,
    /// Timestamp when this fact was persisted/extracted.
    pub extracted_at: DateTime<Utc>,
    /// Method used to extract or record this fact.
    pub extraction_method: ExtractionMethod,
    /// Corroborating canonical evidence identifiers (`fact:...`, `library:...`, `verify:...`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supporting_evidence_ids: Vec<String>,
    /// True when provenance was unrecoverable from pre-MGI storage.
    #[serde(default)]
    pub legacy_unverified: bool,
    /// World-state temporal applicability shape.
    #[serde(default)]
    pub temporal_validity_kind: TemporalValidityKind,
    /// Timestamp when this fact was covered by a consolidation summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summarized_at: Option<DateTime<Utc>>,
    /// Timestamp of the last monotonic decay pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_decayed_at: Option<DateTime<Utc>>,
    /// Audit reason if this fact was invalidated or superseded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalidation_reason: Option<String>,
}

impl MemoryProvenanceRecord {
    /// Builds an unverified legacy record without fabricating missing source attribution.
    #[must_use]
    pub fn legacy_unverified(
        fact_id: Uuid,
        source_persona_id: Option<PersonaId>,
        raw_source: Option<String>,
        raw_confidence: Option<f32>,
        extracted_at: DateTime<Utc>,
    ) -> Self {
        let mut rec = Self {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id,
            epistemic_status: EpistemicStatus::Unknown,
            authority_tier: AuthorityTier::LegacyUnverified,
            confidence: raw_confidence,
            base_confidence: raw_confidence
                .filter(|c| c.is_finite())
                .map_or(0.50, |c| c.clamp(0.0, 0.50)),
            confidence_source: ConfidenceSource::LegacyUnrated,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id,
            source_timestamp: None,
            source_quote_or_ref: raw_source,
            extracted_at,
            extraction_method: ExtractionMethod::LegacyBackfill,
            supporting_evidence_ids: Vec::new(),
            legacy_unverified: true,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
        rec.validate_and_normalize();
        rec
    }

    /// Enforces all epistemic, provenance, quote-length, and confidence-ceiling invariants.
    pub fn validate_and_normalize(&mut self) {
        self.schema_version = EPISTEMIC_SCHEMA_VERSION;
        if let Some(q) = self.source_quote_or_ref.take() {
            let trimmed = q.trim();
            if !trimmed.is_empty() {
                self.source_quote_or_ref = Some(truncate_chars(trimmed, MAX_SOURCE_QUOTE_CHARS));
            }
        }
        let mut seen = HashSet::new();
        self.supporting_evidence_ids
            .retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));

        if self.legacy_unverified {
            let is_consol = matches!(
                self.extraction_method,
                ExtractionMethod::ConsolidationSummarize | ExtractionMethod::ConsolidationReflect
            );
            if !(is_consol && self.epistemic_status == EpistemicStatus::Inferred) {
                self.epistemic_status = EpistemicStatus::Unknown;
            }
            if self.authority_tier > AuthorityTier::LegacyUnverified {
                self.authority_tier = AuthorityTier::LegacyUnverified;
            }
            self.confidence_source = ConfidenceSource::LegacyUnrated;
        }

        if self.epistemic_status == EpistemicStatus::Explicit {
            let has_quote = self
                .source_quote_or_ref
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            if !has_quote {
                self.epistemic_status = EpistemicStatus::Unknown;
                self.authority_tier = AuthorityTier::LegacyUnverified;
                self.legacy_unverified = true;
                self.confidence_source = ConfidenceSource::LegacyUnrated;
            }
        }

        if self.epistemic_status == EpistemicStatus::Verified
            && self.supporting_evidence_ids.is_empty()
        {
            let has_any_provenance = self.source_message_id.is_some()
                || self.source_conversation_id.is_some()
                || self.source_quote_or_ref.is_some();
            if has_any_provenance {
                self.epistemic_status = EpistemicStatus::Inferred;
                if self.authority_tier > AuthorityTier::ModelInferred {
                    self.authority_tier = AuthorityTier::ModelInferred;
                }
            } else {
                self.epistemic_status = EpistemicStatus::Unknown;
                self.authority_tier = AuthorityTier::LegacyUnverified;
                self.legacy_unverified = true;
                self.confidence_source = ConfidenceSource::LegacyUnrated;
            }
        }

        let ceiling = if self.legacy_unverified {
            0.50
        } else {
            self.epistemic_status.confidence_ceiling()
        };
        self.confidence = self
            .confidence
            .filter(|c| c.is_finite())
            .map(|c| c.clamp(0.0, ceiling));
        self.base_confidence = if self.base_confidence.is_finite() {
            self.base_confidence.clamp(0.0, ceiling)
        } else {
            0.50_f32.min(ceiling)
        };
    }

    /// Whether this record may substantiate CoVe verification claims.
    #[must_use]
    pub const fn is_authoritative_for_verification(&self) -> bool {
        !self.legacy_unverified && self.epistemic_status.is_authoritative_for_verification()
    }

    /// Whether this fact may supersede `existing` at `new_effective_at`.
    #[must_use]
    pub fn can_supersede(
        &self,
        existing: &Self,
        new_effective_at: DateTime<Utc>,
        existing_effective_at: Option<DateTime<Utc>>,
    ) -> bool {
        if self.legacy_unverified
            || matches!(
                self.epistemic_status,
                EpistemicStatus::Hypothetical | EpistemicStatus::Unknown
            )
        {
            return false;
        }
        if self.authority_tier < existing.authority_tier {
            return false;
        }
        if let Some(prev_ts) = existing_effective_at
            && new_effective_at < prev_ts
        {
            return false;
        }
        true
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => s[..idx].to_owned(),
        None => s.to_owned(),
    }
}
