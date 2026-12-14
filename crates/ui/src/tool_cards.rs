//! Visible GPUI cards rendering Rig agent tool invocations, sanitized args, outputs, errors, and timings.
//!
//! 1. Responsibility: Renders live `ToolExecutionRecord` badges/cards inside assistant message cards.
//! 2. Why it exists: Keeps tool execution transparent with zero swallowed errors or hidden mutations.
//! 3. Architectural boundaries: Pure GPUI stateless view helpers; never triggers async commands directly.
//! 4. Dependencies: `gpui`, `dreadnought-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered by `crates/ui/src/chat/message_view.rs`.

use dreadnought_core::{FontRole, ToolExecutionRecord, ToolExecutionStatus};
use gpui::{AnyElement, IntoElement, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Renders chronological tool execution cards attached to an assistant message.
#[must_use]
pub fn render_tool_cards(
    records: &[ToolExecutionRecord],
    fonts: &FontManager,
    theme: &ThemeColors,
) -> Option<AnyElement> {
    if records.is_empty() {
        return None;
    }

    let mut container = div().flex().flex_col().gap_1().mt_1();
    for rec in records {
        let (status_label, status_color) = match rec.status {
            ToolExecutionStatus::Running => ("Running", theme.accent),
            ToolExecutionStatus::Completed => ("Completed", theme.success),
            ToolExecutionStatus::Failed => ("Failed", theme.danger),
            ToolExecutionStatus::Denied => ("Denied", theme.warning),
        };
        let duration = rec
            .duration_ms
            .map(|ms| format!(" · {ms}ms"))
            .unwrap_or_default();

        let mut box_div = div()
            .id(gpui::SharedString::from(format!("tool-card-{}", rec.id)))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(
                if matches!(
                    rec.status,
                    ToolExecutionStatus::Failed | ToolExecutionStatus::Denied
                ) {
                    status_color
                } else {
                    theme.border
                },
            )
            .bg(theme.bg_reasoning)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        apply_font_role(div(), fonts, FontRole::Monospace)
                            .text_color(theme.text_primary)
                            .child(format!("Tool: {}", rec.tool_name)),
                    )
                    .child(
                        apply_font_role(div(), fonts, FontRole::Monospace)
                            .text_color(status_color)
                            .child(format!("{status_label}{duration}")),
                    ),
            )
            .child(
                apply_font_role(div(), fonts, FontRole::Monospace)
                    .text_color(theme.text_muted)
                    .child(format!("Args: {}", rec.sanitized_args_json)),
            );

        if let Some(ref summary) = rec.result_summary {
            box_div = box_div.child(
                apply_font_role(div(), fonts, FontRole::Monospace)
                    .text_color(theme.text_primary)
                    .child(format!("Result: {summary}")),
            );
        }
        if let Some(ref err) = rec.error_text {
            box_div = box_div.child(
                apply_font_role(div(), fonts, FontRole::Monospace)
                    .text_color(status_color)
                    .child(format!("Error: {err}")),
            );
        }

        container = container.child(box_div);
    }

    Some(container.into_any_element())
}
