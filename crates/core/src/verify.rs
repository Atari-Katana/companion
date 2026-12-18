//! Chain of Verification (CoV) domain reports, discrepancies, and progress stage types.
//!
//! 1. Responsibility: Defines `VerifyStage`, `VerificationReport`, `VerificationQa`, and `VerificationDiscrepancy`.
//! 2. Why it exists: Keeps verification provenance strictly typed across `verify`, `storage`, and `ui`.
//! 3. Architectural boundaries: Pure domain types; zero HTTP or UI coupling.
//! 4. Dependencies: `chrono`, `serde`, `crate::ids::MessageId`.
//! 5. Relationships: Returned by `VerificationPipeline`, stored by `VerifyRepository`, rendered in `verify_panel.rs`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::MessageId;

/// Live execution stage of a Chain of Verification turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyStage {
    /// Step 1: Producing internal unverified draft (never shown as final output).
    Drafting,
    /// Step 2: Planning independent verification questions.
    PlanningQuestions,
    /// Step 3: Gathering evidence and answering questions without seeing the draft.
    GatheringEvidence {
        /// 1-based current question index.
        question_idx: usize,
        /// Total planned verification questions.
        total: usize,
    },
    /// Step 4 & 5: Cross-checking independent answers against draft claims.
    CrossChecking,
    /// Step 6: Revising draft to resolve discrepancies or qualify unsupported claims.
    Revising,
    /// Step 7: Final verified answer emitted and persisted.
    Completed,
}

impl VerifyStage {
    /// Concise human-readable status label for UI progress badges.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Drafting => "CoV Step 1/6: Drafting internal candidate...".to_owned(),
            Self::PlanningQuestions => {
                "CoV Step 2/6: Planning verification questions...".to_owned()
            }
            Self::GatheringEvidence {
                question_idx,
                total,
            } => format!("CoV Step 3/6: Independent evidence check ({question_idx}/{total})..."),
            Self::CrossChecking => "CoV Step 4-5/6: Cross-checking claims...".to_owned(),
            Self::Revising => "CoV Step 6/6: Revising verified answer...".to_owned(),
            Self::Completed => "Verified".to_owned(),
        }
    }
}

/// Severity classification of a cross-check discrepancy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscrepancySeverity {
    /// Minor phrasing or qualification mismatch.
    Minor,
    /// Draft made an assertion not backed by retrieved evidence.
    Unsupported,
    /// Draft directly contradicted retrieved evidence or independent answers.
    Contradiction,
}

/// Specific discrepancy identified during CoV Step 4 & 5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationDiscrepancy {
    /// Specific claim from the internal draft.
    pub claim: String,
    /// Finding from independent evidence.
    pub expected_from_evidence: String,
    /// Severity level.
    pub severity: DiscrepancySeverity,
    /// Source provenance labels supporting this finding.
    pub evidence_refs: Vec<String>,
}

/// Single independent verification question, retrieved evidence, and draft-free answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationQa {
    /// Atomic verification question targeting a draft claim.
    pub question: String,
    /// Retrieved evidence snippets used to answer `question`.
    pub evidence_snippets: Vec<String>,
    /// Source provenance tags matching `evidence_snippets`.
    pub evidence_sources: Vec<String>,
    /// Answer produced without seeing the internal draft.
    pub independent_answer: String,
}

/// Terminal verification disposition stored inside [`VerificationReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    /// Full verification pipeline completed normally.
    #[default]
    Completed,
    /// Verification step failed; safe qualification fallback was recorded.
    FailedSafeQualified,
    /// Verification skipped because neither draft nor prompt contained verifiable claims.
    SkippedNoClaims,
    /// Verification was cancelled before completion.
    Cancelled,
}

/// Atomic claim verification disposition under memory-grounding checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimVerificationOutcome {
    /// Directly backed by current `Explicit` or `Verified` evidence.
    Supported,
    /// Partially supported or requires stronger qualification.
    PartiallySupported,
    /// Claim lacks supporting authoritative evidence.
    Unsupported,
    /// Directly contradicted by canonical evidence.
    Contradicted,
    /// Refers to superseded historical state rather than current truth.
    HistoricalNotCurrent,
    /// Insufficient evidence to confirm or refute.
    InsufficientEvidence,
}

/// Per-claim grounding audit entry inside [`VerificationReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimVerificationResult {
    /// Atomic claim evaluated against canonical evidence.
    pub claim: String,
    /// Assigned verification disposition.
    pub outcome: ClaimVerificationOutcome,
    /// Supporting or refuting source references.
    pub evidence_refs: Vec<String>,
    /// Optional clarifying note (e.g. historical transition or conflict details).
    pub notes: Option<String>,
}

/// Complete persisted provenance report attached to a verified assistant message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    /// Associated assistant message identifier.
    pub message_id: MessageId,
    /// Verification questions, evidence provenance, and independent answers.
    pub qa_items: Vec<VerificationQa>,
    /// Identified unsupported claims or contradictions.
    pub discrepancies: Vec<VerificationDiscrepancy>,
    /// True when Step 6 altered the draft before final emission.
    pub was_revised: bool,
    /// Terminal verification execution status.
    #[serde(default)]
    pub status: VerificationStatus,
    /// Structured per-claim grounding outcomes.
    #[serde(default)]
    pub claim_verdicts: Vec<ClaimVerificationResult>,
    /// Completion timestamp (UTC).
    pub created_at: DateTime<Utc>,
}
