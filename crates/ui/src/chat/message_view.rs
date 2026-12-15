//! Editorial message cards distinguishing User capsules, Assistant sheets, Reasoning, Tools, and Errors.
//!
//! 1. Responsibility: Renders individual `MessageRecord` entries within a centered editorial column.
//! 2. Why it exists: Separates conversational voice, reasoning traces, tool logs, and CoV provenance.
//! 3. Architectural boundaries: Pure stateless UI rendering helper.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{markdown,theme,tool_cards,typography,verify_panel}`.
//! 5. Relationships: Called for each message in `ChatWorkspaceView::render`.

use std::collections::HashSet;

use companion_core::{
    FontRole, MessageId, MessageRecord, MessageRole, MessageStatus, ToolExecutionRecord,
    VerificationReport, VerifyStage,
};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};

use crate::markdown::render_markdown_with_copy;
use crate::primitives::{ButtonTone, ui_button};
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
    /// Code-block Copy button ID most recently copied for visual `"Copied"` state.
    pub copied_code_id: Option<&'a str>,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Renders a single conversational message inside a centered editorial column (`max_w 820px`).
pub fn render_message_card<V: 'static>(
    props: MessageCardProps<'_>,
    cx: &mut Context<V>,
    on_toggle_reasoning: impl Fn(&mut V, MessageId) + Clone + 'static,
    on_toggle_verify: impl Fn(&mut V, MessageId) + Clone + 'static,
    on_code_copied: impl Fn(&mut V, String) + Clone + 'static,
    on_speak_message: impl Fn(&mut V, String) + Clone + 'static,
) -> AnyElement {
    let msg = props.msg;
    let fonts = props.fonts;
    let theme = props.theme;
    let msg_id = msg.id;

    let role_label = match msg.role {
        MessageRole::User => "You",
        MessageRole::Assistant => "Companion",
        MessageRole::System => "System",
        MessageRole::Tool => "Tool",
    };

    let status_badge = match msg.status {
        MessageStatus::Streaming => Some(("Streaming", theme.accent)),
        MessageStatus::Cancelled => Some(("Cancelled (partial)", theme.warning)),
        MessageStatus::Error => Some(("Error", theme.danger)),
        MessageStatus::Completed => msg.token_count.map(|_| ("Settled", theme.success)),
    };

    let can_speak = msg.role == MessageRole::Assistant
        && msg.status == MessageStatus::Completed
        && !msg.content.trim().is_empty();

    let meta_row = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if msg.role == MessageRole::User {
                    theme.accent_secondary
                } else {
                    theme.text_muted
                })
                .child(role_label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(status_badge.map(|(label, color)| {
                    let tok_text = msg
                        .token_count
                        .map(|t| format!("{label} · {t} tok"))
                        .unwrap_or_else(|| label.to_owned());
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_xs()
                        .text_color(color)
                        .child(tok_text)
                }))
                .children(can_speak.then(|| {
                    let speak_text = msg.content.clone();
                    ui_button(
                        SharedString::from(format!("speak-msg-{msg_id}")),
                        "Speak",
                        ButtonTone::Ghost,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_speak_message(this, speak_text.clone());
                        cx.notify();
                    }))
                })),
        );

    let mut inner = div().flex().flex_col().gap_2().child(meta_row);

    if let Some(reasoning) = msg.reasoning_content.as_deref().filter(|r| !r.is_empty()) {
        inner = inner.child(render_reasoning_trace(
            msg_id,
            reasoning,
            props.expanded_reasoning.contains(&msg_id),
            fonts,
            theme,
            cx,
            on_toggle_reasoning,
        ));
    }

    if !msg.content.is_empty() {
        let body = if msg.role == MessageRole::Assistant {
            render_markdown_with_copy(
                &format!("msg-{msg_id}"),
                &msg.content,
                props.copied_code_id,
                fonts,
                theme,
                cx,
                on_code_copied,
            )
        } else {
            apply_font_role(div(), fonts, FontRole::ChatBody)
                .text_color(theme.text_primary)
                .child(msg.content.clone())
        };
        inner = inner.child(body);
    } else if msg.status == MessageStatus::Streaming {
        inner = inner.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_color(theme.text_muted)
                .child("Drafting response..."),
        );
    }

    if let Some(tool_box) = render_tool_cards(props.tool_executions, fonts, theme) {
        inner = inner.child(tool_box);
    }

    if let Some(verify_box) = render_verification_box(
        VerificationBoxProps {
            msg_id,
            stage: props.verify.stage,
            report: props.verify.report,
            expanded: props.verify.expanded,
            fonts,
            theme,
        },
        cx,
        on_toggle_verify,
    ) {
        inner = inner.child(verify_box);
    }

    let aligned_card = if msg.role == MessageRole::User {
        div().w_full().flex().justify_end().child(
            div()
                .id(SharedString::from(format!("msg-{msg_id}")))
                .w_full()
                .max_w(px(620.0))
                .rounded_xl()
                .border_1()
                .border_color(if msg.status == MessageStatus::Error {
                    theme.danger
                } else {
                    theme.border_strong
                })
                .bg(theme.bg_user)
                .shadow(theme.card_shadow())
                .px_4()
                .py_3()
                .child(inner),
        )
    } else {
        let accent_bar_color = match msg.status {
            MessageStatus::Error => theme.danger,
            MessageStatus::Streaming => theme.accent,
            MessageStatus::Cancelled => theme.warning,
            MessageStatus::Completed => theme.accent,
        };
        div().w_full().child(
            div()
                .id(SharedString::from(format!("msg-{msg_id}")))
                .w_full()
                .rounded_lg()
                .border_1()
                .border_color(if msg.status == MessageStatus::Error {
                    theme.danger
                } else {
                    theme.border
                })
                .bg(theme.bg_sheet)
                .shadow(theme.card_shadow())
                .flex()
                .flex_row()
                .child(
                    div()
                        .w(px(3.0))
                        .flex_shrink_0()
                        .rounded_l_lg()
                        .bg(accent_bar_color),
                )
                .child(div().flex_1().min_w_0().px_5().py_4().child(inner)),
        )
    };

    div()
        .w_full()
        .flex()
        .justify_center()
        .child(div().w_full().max_w(px(820.0)).child(aligned_card))
        .into_any_element()
}

fn render_reasoning_trace<V: 'static>(
    msg_id: MessageId,
    reasoning: &str,
    is_expanded: bool,
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, MessageId) + 'static,
) -> Div {
    let toggle_label = if is_expanded {
        "▼ Reasoning trace (collapse)"
    } else {
        "▶ Reasoning trace (inspect)"
    };
    let mut box_div = div()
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
                        .text_xs()
                        .text_color(theme.text_muted)
                        .child(toggle_label),
                ),
        );
    if is_expanded {
        box_div = box_div.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_xs()
                .text_color(theme.text_muted)
                .child(reasoning.to_owned()),
        );
    }
    box_div
}
