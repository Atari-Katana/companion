//! Collapsible GPUI Chain of Verification progress & provenance panel inside message cards.
//!
//! 1. Responsibility: Renders live CoV pipeline stages and expandable question/evidence/discrepancy details.
//! 2. Why it exists: Makes factual grounding and draft revisions transparent without cluttering final text.
//! 3. Architectural boundaries: Stateless GPUI card section helper.
//! 4. Dependencies: `gpui`, `dreadnought-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/chat/message_view.rs`.

use dreadnought_core::{DiscrepancySeverity, FontRole, MessageId, VerificationReport, VerifyStage};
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
        let summary = format!(
            "{icon} Chain of Verification · {} check(s) · {} discrepancy(ies){}",
            rep.qa_items.len(),
            rep.discrepancies.len(),
            if rep.was_revised {
                " · Revised"
            } else {
                " · Confirmed"
            }
        );
        let badge_color = if !rep.discrepancies.is_empty() {
            theme.warning
        } else {
            theme.success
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
        }
    }

    Some(box_el)
}
