//! Visual message cards distinguishing User, Assistant, Reasoning, Error, and Generation states.
//!
//! 1. Responsibility: Renders individual `MessageRecord` entries with collapsible reasoning blocks.
//! 2. Why it exists: Enforces visual separation between reasoning traces and final answers.
//! 3. Architectural boundaries: Pure stateless UI rendering helper.
//! 4. Dependencies: `gpui`, `dreadnought-core`, `crate::{markdown,theme,typography}`.
//! 5. Relationships: Called for each message in `ChatWorkspaceView`.

use std::collections::HashSet;

use dreadnought_core::{
    FontRole, MessageId, MessageRecord, MessageRole, MessageStatus, ToolExecutionRecord,
    VerificationReport, VerifyStage,
};
use gpui::{AnyElement, Context, SharedString, div, prelude::*};

use crate::markdown::render_markdown;
use crate::theme::{ThemeColors, apply_font_role};
use crate::tool_cards::render_tool_cards;
use crate::typography::FontManager;
use crate::verify_panel::{VerificationBoxProps, render_verification_box};

/// Verification progress and provenance display context for a single message card.
pub struct MessageVerifyContext<'a> {
    /// Live CoV stage if currently running for this message.
    pub stage: Option<&'a VerifyStage>,
    /// Final persisted verification report, if verified.
    pub report: Option<&'a VerificationReport>,
    /// Whether the provenance breakdown is expanded.
    pub expanded: bool,
}

/// View model passed to [`render_message_card`].
pub struct MessageCardProps<'a> {
    /// Target message record.
    pub msg: &'a MessageRecord,
    /// Message IDs whose reasoning traces are expanded.
    pub expanded_reasoning: &'a HashSet<MessageId>,
    /// Verification stage and provenance state for this message.
    pub verify: MessageVerifyContext<'a>,
    /// Chronological Rig tool execution cards attached to this message.
    pub tool_executions: &'a [ToolExecutionRecord],
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Renders a single conversational message card.
pub fn render_message_card<V: 'static>(
    props: MessageCardProps<'_>,
    cx: &mut Context<V>,
    on_toggle_reasoning: impl Fn(&mut V, MessageId) + Clone + 'static,
    on_toggle_verify: impl Fn(&mut V, MessageId) + Clone + 'static,
) -> AnyElement {
    let msg = props.msg;
    let expanded_reasoning = props.expanded_reasoning;
    let verify_ctx = props.verify;
    let fonts = props.fonts;
    let theme = props.theme;
    let msg_id = msg.id;
    let role_label = match msg.role {
        MessageRole::User => "You",
        MessageRole::Assistant => "Dreadnought",
        MessageRole::System => "System",
        MessageRole::Tool => "Tool",
    };

    let status_badge = match msg.status {
        MessageStatus::Streaming => Some(("Streaming...", theme.accent)),
        MessageStatus::Cancelled => Some(("Cancelled (partial)", theme.warning)),
        MessageStatus::Error => Some(("Error", theme.danger)),
        MessageStatus::Completed => msg.token_count.map(|_| ("Completed", theme.success)),
    };

    let card_bg = match msg.role {
        MessageRole::User => theme.bg_user,
        _ => theme.bg_card,
    };

    let mut card = div()
        .id(SharedString::from(format!("msg-{msg_id}")))
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(if msg.status == MessageStatus::Error {
            theme.danger
        } else {
            theme.border
        })
        .bg(card_bg)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .text_color(theme.text_muted)
                        .child(role_label),
                )
                .children(status_badge.map(|(label, color)| {
                    let tok_text = msg
                        .token_count
                        .map(|t| format!("{label} · {t} tok"))
                        .unwrap_or_else(|| label.to_owned());
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(color)
                        .child(tok_text)
                })),
        );

    if let Some(reasoning) = msg.reasoning_content.as_deref().filter(|r| !r.is_empty()) {
        let is_expanded = expanded_reasoning.contains(&msg_id);
        let toggle_label = if is_expanded {
            "▼ Reasoning / Thinking (click to collapse)"
        } else {
            "▶ Reasoning / Thinking (click to inspect)"
        };
        let on_toggle = on_toggle_reasoning.clone();
        let mut reasoning_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg_reasoning)
            .child(
                div()
                    .id(SharedString::from(format!("toggle-reason-{msg_id}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_toggle(this, msg_id);
                        cx.notify();
                    }))
                    .child(
                        apply_font_role(div(), fonts, FontRole::Monospace)
                            .text_color(theme.text_muted)
                            .child(toggle_label),
                    ),
            );
        if is_expanded {
            reasoning_box = reasoning_box.child(
                apply_font_role(div(), fonts, FontRole::Monospace)
                    .text_color(theme.text_muted)
                    .child(reasoning.to_owned()),
            );
        }
        card = card.child(reasoning_box);
    }

    if !msg.content.is_empty() {
        let body = if msg.role == MessageRole::Assistant {
            render_markdown(&format!("msg-{msg_id}"), &msg.content, fonts, theme)
        } else {
            apply_font_role(div(), fonts, FontRole::ChatBody)
                .text_color(theme.text_primary)
                .child(msg.content.clone())
        };
        card = card.child(body);
    } else if msg.status == MessageStatus::Streaming {
        card = card.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_color(theme.text_muted)
                .child("Waiting for tokens..."),
        );
    }

    if let Some(tool_box) = render_tool_cards(props.tool_executions, fonts, theme) {
        card = card.child(tool_box);
    }

    if let Some(verify_box) = render_verification_box(
        VerificationBoxProps {
            msg_id,
            stage: verify_ctx.stage,
            report: verify_ctx.report,
            expanded: verify_ctx.expanded,
            fonts,
            theme,
        },
        cx,
        on_toggle_verify,
    ) {
        card = card.child(verify_box);
    }

    card.into_any_element()
}
