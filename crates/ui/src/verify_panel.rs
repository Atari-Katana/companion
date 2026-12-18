//! Collapsible GPUI Chain of Verification progress & provenance panel inside message cards.
//!
//! 1. Responsibility: Renders live CoV pipeline stages and expandable question/evidence/discrepancy details.
//! 2. Why it exists: Makes factual grounding and draft revisions transparent without cluttering final text.
//! 3. Architectural boundaries: Stateless GPUI card section helper.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/chat/message_view.rs`.

use companion_core::{
    ClaimVerificationOutcome, DiscrepancySeverity, FontRole, MessageId, VerificationReport,
    VerificationStatus, VerifyStage,
};
use gpui::{Context, Div, SharedString, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Read-only view model for [`render_verification_box`].
pub struct VerificationBoxProps<'a> {
    /// Assistant message ID.
    pub msg_id: MessageId,
    /// Active verification stage if still running.
    pub stage: Option<&'a VerifyStage>,
    /// Persisted verification provenance report, if completed.
    pub report: Option<&'a VerificationReport>,
    /// True if provenance breakdown details are expanded.
    pub expanded: bool,
    /// Typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Renders live CoV stage progress indicator or collapsible provenance details for an assistant message.
pub fn render_verification_box<V: 'static>(
    props: VerificationBoxProps<'_>,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, MessageId) + Clone + 'static,
) -> Option<Div> {
    let msg_id = props.msg_id;
    let stage = props.stage;
    let report = props.report;
    let expanded = props.expanded;
    let fonts = props.fonts;
    let theme = props.theme;
    if stage.is_none() && report.is_none() {
        return None;
    }

    let mut box_el = div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg_panel);

    if let Some(st) = stage
        && !matches!(st, VerifyStage::Completed)
    {
        box_el = box_el.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_color(theme.accent)
                .child(st.label()),
        );
    }

    if let Some(rep) = report {
        let icon = if expanded { "▼" } else { "▶" };
        let (status_suffix, tone) = verification_badge_status(rep);
        let summary = format!(
            "{icon} Chain of Verification · {} check(s) · {} discrepancy(ies){status_suffix}",
            rep.qa_items.len(),
            rep.discrepancies.len(),
        );
        let badge_color = match tone {
            VerificationBadgeTone::Success => theme.success,
            VerificationBadgeTone::Warning => theme.warning,
            VerificationBadgeTone::Muted => theme.text_muted,
        };

        box_el = box_el.child(
            div()
                .id(SharedString::from(format!("toggle-verify-{msg_id}")))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_toggle(this, msg_id);
                    cx.notify();
                }))
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(badge_color)
                        .child(summary),
                ),
        );

        if expanded {
            for (idx, qa) in rep.qa_items.iter().enumerate() {
                let sources = if qa.evidence_sources.is_empty() {
                    "none".to_owned()
                } else {
                    qa.evidence_sources.join(", ")
                };
                box_el = box_el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .p_1p5()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .text_color(theme.text_primary)
                                .child(format!("Q{}: {}", idx + 1, qa.question)),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .text_color(theme.text_muted)
                                .child(format!("Independent Answer: {}", qa.independent_answer)),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .text_color(theme.accent)
                                .child(format!("Evidence Provenance: {sources}")),
                        ),
                );
            }
            for disc in &rep.discrepancies {
                let sev = match disc.severity {
                    DiscrepancySeverity::Contradiction => "CONTRADICTION",
                    DiscrepancySeverity::Unsupported => "UNSUPPORTED",
                    DiscrepancySeverity::Minor => "MINOR",
                };
                box_el = box_el.child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(theme.warning)
                        .child(format!(
                            "[{sev}] Draft: '{}' -> Verified: '{}'",
                            disc.claim, disc.expected_from_evidence
                        )),
                );
            }
            if !rep.claim_verdicts.is_empty() {
                let supported = rep
                    .claim_verdicts
                    .iter()
                    .filter(|c| c.outcome == ClaimVerificationOutcome::Supported)
                    .count();
                let unverified = rep.claim_verdicts.len().saturating_sub(supported);
                box_el = box_el.child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Claims: {supported} supported · {unverified} flagged/unconfirmed"
                        )),
                );
            }
        }
    }

    Some(box_el)
}

/// Visual tone for a CoV message summary badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationBadgeTone {
    /// Claims checked and confirmed without discrepancy.
    Success,
    /// Discrepancy, revision, unconfirmed claim, or failed verification requiring caution.
    Warning,
    /// Cancelled or skipped with no verifiable claims.
    Muted,
}

/// Computes the CoV badge status suffix and visual tone from the full [`VerificationReport`].
#[must_use]
pub fn verification_badge_status(
    rep: &VerificationReport,
) -> (&'static str, VerificationBadgeTone) {
    match rep.status {
        VerificationStatus::FailedSafeQualified => (
            " · Verification Failed (Unconfirmed)",
            VerificationBadgeTone::Warning,
        ),
        VerificationStatus::SkippedNoClaims => {
            (" · No Verifiable Claims", VerificationBadgeTone::Muted)
        }
        VerificationStatus::Cancelled => {
            (" · Verification Cancelled", VerificationBadgeTone::Muted)
        }
        VerificationStatus::Completed => {
            if rep.was_revised {
                (" · Revised", VerificationBadgeTone::Warning)
            } else if !rep.discrepancies.is_empty()
                || rep
                    .claim_verdicts
                    .iter()
                    .any(|c| c.outcome != ClaimVerificationOutcome::Supported)
            {
                (" · Needs Attention", VerificationBadgeTone::Warning)
            } else {
                (" · Confirmed", VerificationBadgeTone::Success)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use companion_core::ClaimVerificationResult;

    fn base_report(status: VerificationStatus) -> VerificationReport {
        VerificationReport {
            message_id: MessageId::new(),
            qa_items: Vec::new(),
            discrepancies: Vec::new(),
            was_revised: false,
            status,
            claim_verdicts: Vec::new(),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn failed_skipped_and_cancelled_reports_never_render_confirmed() {
        for status in [
            VerificationStatus::FailedSafeQualified,
            VerificationStatus::SkippedNoClaims,
            VerificationStatus::Cancelled,
        ] {
            let rep = base_report(status);
            let (label, tone) = verification_badge_status(&rep);
            assert!(
                !label.contains("Confirmed"),
                "false Confirmed on {status:?}: {label}"
            );
            assert_ne!(tone, VerificationBadgeTone::Success);
        }

        let mut unconfirmed_done = base_report(VerificationStatus::Completed);
        unconfirmed_done
            .claim_verdicts
            .push(ClaimVerificationResult {
                claim: "Unverified detail".into(),
                outcome: ClaimVerificationOutcome::InsufficientEvidence,
                evidence_refs: Vec::new(),
                notes: None,
            });
        let (label, tone) = verification_badge_status(&unconfirmed_done);
        assert_eq!(label, " · Needs Attention");
        assert_eq!(tone, VerificationBadgeTone::Warning);

        let mut confirmed = base_report(VerificationStatus::Completed);
        confirmed.claim_verdicts.push(ClaimVerificationResult {
            claim: "Verified detail".into(),
            outcome: ClaimVerificationOutcome::Supported,
            evidence_refs: vec!["turn:1".into()],
            notes: None,
        });
        assert_eq!(
            verification_badge_status(&confirmed),
            (" · Confirmed", VerificationBadgeTone::Success)
        );
    }
}
