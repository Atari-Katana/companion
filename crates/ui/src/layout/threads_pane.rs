//! Conversation thread switcher, inline rename input, and delete controls inside Inspector Studio.
//!
//! 1. Responsibility: Renders per-persona conversation threads with inline rename (`Escape` stops propagation) and delete.
//! 2. Why it exists: Keeps `inspector.rs` cleanly under 500 lines and implements interactive thread CRUD (`ISS-028`).
//! 3. Architectural boundaries: Submodule of `layout`; dispatches `UiCommand` via `ChatWorkspaceView`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{bridge,chat,primitives,text_edit,theme,typography}`.
//! 5. Relationships: Rendered by `crates/ui/src/layout/inspector.rs` for `InspectorPane::Threads`.

use companion_core::{ConversationId, ConversationRecord, FontRole};
use gpui::{Context, Div, FontWeight, KeyDownEvent, SharedString, Window, div, prelude::*};

use crate::bridge::UiCommand;
use crate::chat::view::ChatWorkspaceView;
use crate::primitives::{ButtonTone, ui_button};
use crate::text_edit::TextKeyOutcome;
use crate::theme::{ThemeColors, apply_font_role};

/// Renders the Threads pane (`390px`-safe) with inline rename and delete actions.
pub(super) fn render_threads_pane(
    view: &ChatWorkspaceView,
    theme: &ThemeColors,
    window: &Window,
    cx: &mut Context<ChatWorkspaceView>,
) -> Div {
    let fonts = &view.fonts;
    let conversations: &[ConversationRecord] = &view.conversations;
    let active_conversation: Option<ConversationId> = view.active_conversation;

    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_1p5()
        .pb_2()
        .border_b_1()
        .border_color(theme.border)
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .min_w_0()
                .text_xs()
                .text_color(theme.text_muted)
                .child(format!(
                    "{} · {} threads",
                    view.persona_name,
                    conversations.len()
                )),
        )
        .child(
            ui_button("new-chat-btn", "+ New Thread", ButtonTone::Primary, theme).on_click(
                cx.listener(|this, _, _, cx| {
                    this.send_cmd(UiCommand::NewConversation);
                    cx.notify();
                }),
            ),
        );

    let mut list = div().flex().flex_col().gap_1p5();
    for conv in conversations {
        let cid = conv.id;
        let selected = active_conversation == Some(cid);
        let is_renaming = view.renaming_conversation == Some(cid);
        let initial_title = conv.title.clone();

        let mut card = div()
            .id(SharedString::from(format!("conv-{cid}")))
            .flex()
            .flex_col()
            .gap_1p5()
            .px_2p5()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(if selected { theme.accent } else { theme.border })
            .bg(if selected {
                theme.bg_sheet
            } else {
                theme.bg_card
            });

        if is_renaming {
            let input_el = view.thread_rename_input.render(
                window,
                fonts,
                theme,
                cx,
                |this, w| w.focus(this.thread_rename_input.focus_handle()),
                move |this, ev: &KeyDownEvent, _, cx| match this
                    .thread_rename_input
                    .handle_key_down(ev, cx)
                {
                    TextKeyOutcome::Submit => {
                        let title = this.thread_rename_input.text().trim().to_owned();
                        if !title.is_empty() {
                            this.send_cmd(UiCommand::RenameConversation {
                                conversation_id: cid,
                                title,
                            });
                        }
                        this.renaming_conversation = None;
                        cx.notify();
                    }
                    TextKeyOutcome::Cancel => {
                        this.renaming_conversation = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    _ => cx.notify(),
                },
            );
            card = card.child(input_el).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        ui_button(
                            SharedString::from(format!("conv-save-{cid}")),
                            "Save",
                            ButtonTone::Primary,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let title = this.thread_rename_input.text().trim().to_owned();
                            if !title.is_empty() {
                                this.send_cmd(UiCommand::RenameConversation {
                                    conversation_id: cid,
                                    title,
                                });
                            }
                            this.renaming_conversation = None;
                            cx.notify();
                        })),
                    )
                    .child(
                        ui_button(
                            SharedString::from(format!("conv-cancel-{cid}")),
                            "Cancel",
                            ButtonTone::Ghost,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.renaming_conversation = None;
                            cx.notify();
                        })),
                    ),
            );
        } else {
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .id(SharedString::from(format!("conv-select-{cid}")))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.send_cmd(UiCommand::SelectConversation {
                                    conversation_id: cid,
                                });
                                cx.notify();
                            }))
                            .child(
                                apply_font_role(div(), fonts, FontRole::GeneralUi)
                                    .min_w_0()
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(theme.text_primary)
                                    .child(conv.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                ui_button(
                                    SharedString::from(format!("conv-rename-{cid}")),
                                    "Rename",
                                    ButtonTone::Ghost,
                                    theme,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.renaming_conversation = Some(cid);
                                        this.thread_rename_input.set_text(initial_title.clone());
                                        window.focus(this.thread_rename_input.focus_handle());
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                ui_button(
                                    SharedString::from(format!("conv-del-{cid}")),
                                    "Del",
                                    ButtonTone::Danger,
                                    theme,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.send_cmd(UiCommand::DeleteConversation {
                                            conversation_id: cid,
                                        });
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            );
        }
        list = list.child(card);
    }

    div().flex().flex_col().gap_3().child(header).child(list)
}
