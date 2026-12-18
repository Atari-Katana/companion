//! Memory-grounding CoVe policy, provenance snippet formatting, and deterministic claim guards.

use std::collections::HashSet;

use companion_core::{
    AuthorityTier, ClaimVerificationOutcome, ClaimVerificationResult, DiscrepancySeverity,
    EpistemicStatus, VerificationDiscrepancy, VerificationQa,
};
use companion_memory::{RecallBundle, RetrievedEvidence};

const MEMORY_GROUNDING_CUES: &[&str] = &[
    "remember",
    "recall",
    "you told me",
    "you said",
    "we discussed",
    "we decided",
    "we agreed",
    "last time",
    "previously",
    "used to",
    "history",
    "earlier",
    "formerly",
    "originally",
    "i prefer",
    "i live",
    "my name",
    "my favorite",
    "what did i",
    "did i tell",
    "have i mentioned",
];

const RECOLLECTION_ASSERTIONS: &[&str] = &[
    "i remember",
    "i recall",
    "you told me",
    "you said",
    "you mentioned",
    "we discussed",
    "we decided",
    "we agreed",
    "last time we",
    "you previously",
    "back when",
    "as we talked about",
];

/// Determines when a turn warrants full autobiographical/historical memory-grounding scrutiny.
#[must_use]
pub fn needs_memory_grounding(user_text: &str, draft: &str) -> bool {
    let u = user_text.to_ascii_lowercase();
    let d = draft.to_ascii_lowercase();
    MEMORY_GROUNDING_CUES
        .iter()
        .any(|cue| u.contains(cue) || d.contains(cue))
}

/// Converts authoritative records inside [`RecallBundle`] into blind Step 3 evidence pairs.
///
/// Never feeds unverified inferences, hypotheses, legacy/unknown rows, or unconfirmed
/// agent-tool assertions into Step 3 as corroborating truth.
#[must_use]
pub fn bundle_to_evidence_pairs(
    bundle: &RecallBundle,
    cap: usize,
) -> Vec<(String, Option<String>)> {
    let cap = cap.clamp(1, 10);
    let mut out = Vec::with_capacity(cap);
    for ev in bundle.current.iter().filter(|e| is_step3_authoritative(e)) {
        if out.len() >= cap {
            break;
        }
        out.push(format_pair(ev, false));
    }
    for ev in bundle
        .historical
        .iter()
        .filter(|e| is_step3_authoritative(e))
    {
        if out.len() >= cap {
            break;
        }
        out.push(format_pair(ev, true));
    }
    out
}

fn is_step3_authoritative(ev: &RetrievedEvidence) -> bool {
    ev.provenance
        .epistemic_status
        .is_authoritative_for_verification()
        && !ev.provenance.legacy_unverified
        && ev.provenance.authority_tier >= AuthorityTier::VerifiedEvidence
}

fn format_pair(ev: &RetrievedEvidence, is_hist: bool) -> (String, Option<String>) {
    let status = match ev.provenance.epistemic_status {
        EpistemicStatus::Explicit => "explicit",
        EpistemicStatus::Verified => "verified",
        EpistemicStatus::Inferred => "inferred - UNVERIFIED",
        EpistemicStatus::Hypothetical => "hypothetical - UNVERIFIED",
        EpistemicStatus::Unknown => "legacy/unknown - UNVERIFIED",
    };
    let date = ev
        .provenance
        .source_timestamp
        .unwrap_or(ev.fact.valid_from)
        .format("%Y-%m-%d");
    let conflict = if ev.has_open_conflict {
        " | CONFLICT"
    } else {
        ""
    };
    let hist = if is_hist {
        " | HISTORICAL / SUPERSEDED"
    } else {
        ""
    };
    let annotated = format!(
        "[{status} | recorded {date}{hist}{conflict}] {}",
        ev.fact.text
    );
    let src = if is_hist {
        Some(format!(
            "historical:{}",
            ev.fact.source.as_deref().unwrap_or("memory")
        ))
    } else {
        ev.fact.source.clone()
    };
    (annotated, src)
}

/// Applies deterministic memory-grounding checks and computes structured claim verdicts.
pub fn apply_memory_grounding_checks(
    user_text: &str,
    draft: &str,
    qa_items: &[VerificationQa],
    discrepancies: &mut Vec<VerificationDiscrepancy>,
) -> Vec<ClaimVerificationResult> {
    let mut verdicts = Vec::with_capacity(qa_items.len().max(discrepancies.len()));
    let draft_lower = draft.to_ascii_lowercase();
    let asserts_recollection = RECOLLECTION_ASSERTIONS
        .iter()
        .any(|cue| draft_lower.contains(cue));
    let grounding_active = needs_memory_grounding(user_text, draft) || asserts_recollection;

    let mut used_discs = HashSet::new();

    for qa in qa_items {
        let matched_idx = find_matching_discrepancy(qa, discrepancies, &used_discs);
        let ans_lower = qa.independent_answer.to_ascii_lowercase();
        let ans_insufficient = ans_lower.contains("insufficient evidence")
            || ans_lower.contains("cannot establish")
            || ans_lower.contains("no record");
        let has_authoritative_evidence = qa.evidence_snippets.iter().any(|s| {
            let trimmed = s.trim_start();
            trimmed.starts_with("[explicit ") || trimmed.starts_with("[verified ")
        }) || qa
            .evidence_sources
            .iter()
            .any(|s| s.starts_with("library:") || s.starts_with("app:"));
        let has_only_historical = !qa.evidence_snippets.is_empty()
            && qa
                .evidence_snippets
                .iter()
                .all(|s| s.contains(" | HISTORICAL / SUPERSEDED]"));

        if let Some(d_idx) = matched_idx {
            used_discs.insert(d_idx);
            let d = discrepancies[d_idx].clone();
            let outcome = match d.severity {
                DiscrepancySeverity::Contradiction => {
                    if claim_conflicts_with_historical_state(
                        &d.claim,
                        &d.evidence_refs,
                        &qa.evidence_snippets,
                        has_only_historical,
                    ) {
                        ClaimVerificationOutcome::HistoricalNotCurrent
                    } else {
                        ClaimVerificationOutcome::Contradicted
                    }
                }
                DiscrepancySeverity::Unsupported => {
                    if ans_insufficient {
                        ClaimVerificationOutcome::InsufficientEvidence
                    } else {
                        ClaimVerificationOutcome::Unsupported
                    }
                }
                DiscrepancySeverity::Minor => ClaimVerificationOutcome::PartiallySupported,
            };
            verdicts.push(ClaimVerificationResult {
                claim: d.claim,
                outcome,
                evidence_refs: if d.evidence_refs.is_empty() {
                    qa.evidence_sources.clone()
                } else {
                    d.evidence_refs
                },
                notes: Some(d.expected_from_evidence),
            });
            continue;
        }

        // Deterministic guard: catch unsupported autobiographical assertions missed by LLM cross-check.
        if grounding_active
            && !asserts_recollection_is_supported(
                asserts_recollection,
                has_authoritative_evidence,
                ans_insufficient,
            )
        {
            let expected = if has_only_historical {
                "Only superseded historical evidence exists; do not present it as current state."
                    .to_owned()
            } else {
                "Insufficient authoritative memory evidence to confirm recollection; acknowledge uncertainty without inventing details.".to_owned()
            };
            let outcome = if has_only_historical {
                ClaimVerificationOutcome::HistoricalNotCurrent
            } else {
                ClaimVerificationOutcome::Unsupported
            };
            used_discs.insert(discrepancies.len());
            discrepancies.push(VerificationDiscrepancy {
                claim: qa.question.clone(),
                expected_from_evidence: expected.clone(),
                severity: DiscrepancySeverity::Unsupported,
                evidence_refs: qa.evidence_sources.clone(),
            });
            verdicts.push(ClaimVerificationResult {
                claim: qa.question.clone(),
                outcome,
                evidence_refs: qa.evidence_sources.clone(),
                notes: Some(expected),
            });
            continue;
        }

        verdicts.push(ClaimVerificationResult {
            claim: qa.question.clone(),
            outcome: if ans_insufficient && grounding_active {
                ClaimVerificationOutcome::InsufficientEvidence
            } else {
                ClaimVerificationOutcome::Supported
            },
            evidence_refs: qa.evidence_sources.clone(),
            notes: Some(qa.independent_answer.clone()),
        });
    }

    for (idx, d) in discrepancies.iter().enumerate() {
        if !used_discs.contains(&idx) && !d.claim.trim().is_empty() {
            let outcome = match d.severity {
                DiscrepancySeverity::Contradiction => ClaimVerificationOutcome::Contradicted,
                DiscrepancySeverity::Unsupported => ClaimVerificationOutcome::Unsupported,
                DiscrepancySeverity::Minor => ClaimVerificationOutcome::PartiallySupported,
            };
            verdicts.push(ClaimVerificationResult {
                claim: d.claim.clone(),
                outcome,
                evidence_refs: d.evidence_refs.clone(),
                notes: Some(d.expected_from_evidence.clone()),
            });
        }
    }

    verdicts
}

fn asserts_recollection_is_supported(
    asserts_recollection: bool,
    has_authoritative_evidence: bool,
    ans_insufficient: bool,
) -> bool {
    !asserts_recollection || (has_authoritative_evidence && !ans_insufficient)
}

fn norm_word_set(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| w.len() >= 3 || w.chars().all(|c| c.is_ascii_digit()))
        .collect()
}

fn find_matching_discrepancy(
    qa: &VerificationQa,
    discrepancies: &[VerificationDiscrepancy],
    used: &HashSet<usize>,
) -> Option<usize> {
    let q_words = norm_word_set(&format!("{} {}", qa.question, qa.independent_answer));
    let mut best: Option<(usize, usize)> = None;
    for (idx, d) in discrepancies.iter().enumerate() {
        if used.contains(&idx) || d.claim.trim().is_empty() {
            continue;
        }
        let d_words = norm_word_set(&format!("{} {}", d.claim, d.expected_from_evidence));
        let overlap = q_words.intersection(&d_words).count();
        let ref_overlap = d
            .evidence_refs
            .iter()
            .filter(|r| qa.evidence_sources.iter().any(|s| s == *r))
            .count();
        let score = overlap * 2 + ref_overlap;
        if best.is_none_or(|(_, b_score)| score > b_score) {
            best = Some((idx, score));
        }
    }
    best.and_then(|(idx, score)| if score > 0 { Some(idx) } else { None })
}

fn claim_conflicts_with_historical_state(
    claim: &str,
    evidence_refs: &[String],
    evidence_snippets: &[String],
    has_only_historical: bool,
) -> bool {
    if has_only_historical || evidence_refs.iter().any(|r| r.starts_with("historical:")) {
        return true;
    }
    let claim_words = norm_word_set(claim);
    evidence_snippets.iter().any(|snip| {
        if !snip.contains(" | HISTORICAL / SUPERSEDED]") {
            return false;
        }
        let snip_words = norm_word_set(snip);
        claim_words.intersection(&snip_words).count() >= 2
    })
}
