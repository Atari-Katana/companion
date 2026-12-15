//! Editorial conversation stage header, empty-stage welcome, and dismissible alert banners.
//!
//! 1. Responsibility: Renders the calm thread title strip, empty-stage prompt, and error banners.
//! 2. Why it exists: Replaces crowded toolbars and tall sidebars with a spacious editorial canvas.
//! 3. Architectural boundaries: Stateless GPUI helper components inside `chat/`.
//! 4. Dependencies: `gpui`, `companion-{core,progress}`, `crate::{layout,primitives,theme,typography}`.
//! 5. Relationships: Mounted at the top of the center conversation column in `chat/view.rs`.

use companion_core::{FontRole, LibraryFileRecord, OperationId};
use companion_progress::OperationFailure;
use gpui::{Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};

use crate::beacons::render_beacon_toast;
use crate::bridge::UiCommand;
use crate::chat::composer::{ComposerAction, ComposerProps};
use crate::chat::message_view::{MessageCardProps, MessageVerifyContext, render_message_card};
use crate::chat::view::ChatWorkspaceView;
use crate::layout::InspectorPane;
use crate::library_panel::render_new_files_banner;
use crate::primitives::{ButtonTone, section_eyebrow, ui_button};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Read-only view model for [`render_thread_strip`].
pub struct ThreadStripProps<'a> {
    /// Active persona name.
    pub persona_name: &'a str,
    /// Title of the currently selected conversation, if hydrated.
    pub conversation_title: Option<&'a str>,
    /// Currently open Inspector pane, if any.
    pub active_inspector: Option<InspectorPane>,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active color palette.
    pub theme: &'a ThemeColors,
}

/// Renders the calm editorial strip above the conversation scroll area.
pub fn render_thread_strip<V: 'static>(
    props: ThreadStripProps<'_>,
    cx: &mut Context<V>,
    on_open_threads: impl Fn(&mut V) + 'static,
    on_new_thread: impl Fn(&mut V) + 'static,
) -> Div {
    let theme = props.theme;
    let fonts = props.fonts;
    let title = props.conversation_title.unwrap_or("New Conversation");
    let threads_open = props.active_inspector == Some(InspectorPane::Threads);

    div()
        .w_full()
        .px_6()
        .py_2()
        .bg(theme.bg_panel)
        .border_b_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .child(props.persona_name.to_owned()),
                )
                .child(div().text_xs().text_color(theme.text_muted).child("/"))
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .text_color(theme.text_primary)
                        .child(title.to_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    ui_button(
                        "stage-threads-btn",
                        if threads_open {
                            "Hide Threads"
                        } else {
                            "Threads"
                        },
                        if threads_open {
                            ButtonTone::Primary
                        } else {
                            ButtonTone::Ghost
                        },
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_open_threads(this);
                        cx.notify();
                    })),
                )
                .child(
                    ui_button("stage-new-chat-btn", "+ New", ButtonTone::Secondary, theme)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_new_thread(this);
                            cx.notify();
                        })),
                ),
        )
}

/// Renders the centered archival empty-stage welcome surface before the first message.
pub fn render_empty_stage(persona_name: &str, fonts: &FontManager, theme: &ThemeColors) -> Div {
    div()
        .w_full()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            div()
                .w_full()
                .max_w(px(620.0))
                .rounded_xl()
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.bg_card)
                .shadow(theme.card_shadow())
                .p_6()
                .flex()
                .flex_col()
                .gap_3()
                .child(section_eyebrow("COMPANION · VICTORIAN PARCHMENT", theme))
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .text_color(theme.text_primary)
                        .child(format!("Ready with {persona_name}")),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::ChatBody)
                        .text_color(theme.text_muted)
                        .child(
                            "Local-first reasoning, Engram memory, Rig tools, Chain of Verification, and Attention Beacons stay cleanly separated without clutter.",
                        ),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_xs()
                        .text_color(theme.text_muted)
                        .child("Shortcuts: Enter Send · Shift+Enter Newline · Ctrl+Shift+B Beacons · Esc Close Drawer"),
                ),
        )
}

/// Renders a dismissible error banner in the editorial stage.
pub fn render_error_banner<V: 'static>(
    id: &str,
    message: String,
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_dismiss: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Div {
    div()
        .px_4()
        .py_2()
        .bg(theme.danger.opacity(0.14))
        .border_b_1()
        .border_color(theme.danger)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .text_color(theme.text_primary)
                .child(message),
        )
        .child(
            ui_button(
                SharedString::from(id.to_owned()),
                "Dismiss",
                ButtonTone::Ghost,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| on_dismiss(this, cx))),
        )
}

/// Renders all operation failure banners from `ProgressSnapshot`.
pub fn render_operation_error_banners<V: 'static>(
    errors: &[OperationFailure],
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_dismiss: impl Fn(&mut V, OperationId) + Clone + 'static,
) -> Vec<Div> {
    errors
        .iter()
        .map(|op_err| {
            let op_id = op_err.id;
            let dismiss_fn = on_dismiss.clone();
            render_error_banner(
                &format!("dismiss-op-{op_id}"),
                format!("{} failed: {}", op_err.label, op_err.error),
                fonts,
                theme,
                cx,
                move |this, _| dismiss_fn(this, op_id),
            )
        })
        .collect()
}

impl ChatWorkspaceView {
    /// Assembles the center editorial conversation column (strip, alerts, stream, composer).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_center_stage(
        &self,
        active_title: Option<&str>,
        recent_errors: &[OperationFailure],
        new_lib_files: &[&LibraryFileRecord],
        streaming: bool,
        theme: &ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let thread_strip = render_thread_strip(
            ThreadStripProps {
                persona_name: &self.persona_name,
                conversation_title: active_title,
                active_inspector: self.active_inspector,
                fonts: &self.fonts,
                theme,
            },
            cx,
            |this| this.toggle_inspector(InspectorPane::Threads),
            |this| this.send_cmd(UiCommand::NewConversation),
        );

        let mut center_col = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.bg_canvas)
            .child(thread_strip);

        if let Some(err) = self.engine_banner_error.clone() {
            center_col = center_col.child(render_error_banner(
                "dismiss-engine-err",
                err,
                &self.fonts,
                theme,
                cx,
                |this, cx| {
                    this.engine_banner_error = None;
                    cx.notify();
                },
            ));
        }

        if let Some(err) = self.action_banner_error.clone() {
            center_col = center_col.child(render_error_banner(
                "dismiss-banner-err",
                err,
                &self.fonts,
                theme,
                cx,
                |this, cx| {
                    this.action_banner_error = None;
                    cx.notify();
                },
            ));
        }

        center_col = center_col.children(render_operation_error_banners(
            recent_errors,
            &self.fonts,
            theme,
            cx,
            |this, op_id| {
                this.send_cmd(UiCommand::DismissProgressError {
                    operation_id: op_id,
                });
            },
        ));

        if !new_lib_files.is_empty() {
            center_col = center_col.child(render_new_files_banner(
                new_lib_files,
                &self.fonts,
                theme,
                cx,
                |this: &mut Self, file_id| {
                    this.send_cmd(UiCommand::IngestLibraryFile {
                        file_id,
                        allow_declined: false,
                    });
                },
                |this: &mut Self, file_id| this.send_cmd(UiCommand::DeferLibraryFile { file_id }),
                |this: &mut Self, file_id| this.send_cmd(UiCommand::DeclineLibraryFile { file_id }),
            ));
        }

        if let Some(ref toast) = self.toast_beacon
            && self.active_inspector != Some(InspectorPane::Beacons)
        {
            center_col = center_col.child(render_beacon_toast(
                toast,
                self.quiet_config.toast_timeout_secs,
                &self.fonts,
                theme,
                cx,
                |this: &mut Self| {
                    this.set_inspector(Some(InspectorPane::Beacons));
                },
                |this: &mut Self, _| {
                    this.dismiss_toast();
                },
            ));
        }

        if self.messages.is_empty() {
            center_col =
                center_col.child(render_empty_stage(&self.persona_name, &self.fonts, theme));
        } else {
            let messages_list = div()
                .id("chat-message-scroll")
                .track_scroll(&self.scroll_handle)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_4()
                .p_6()
                .overflow_y_scroll()
                .children(self.messages.iter().map(|msg| {
                    render_message_card(
                        MessageCardProps {
                            msg,
                            expanded_reasoning: &self.expanded_reasoning,
                            verify: MessageVerifyContext {
                                stage: self.verify_stages.get(&msg.id),
                                report: self.verify_reports.get(&msg.id),
                                expanded: self.expanded_verifications.contains(&msg.id),
                            },
                            tool_executions: self
                                .tool_executions
                                .get(&msg.id)
                                .map_or(&[], Vec::as_slice),
                            copied_code_id: self.copied_code_id.as_deref(),
                            fonts: &self.fonts,
                            theme,
                        },
                        cx,
                        |this, id| this.toggle_reasoning(id),
                        |this, id| this.toggle_verification_panel(id),
                        |this, copy_id| this.copied_code_id = Some(copy_id),
                        |this, text| this.send_cmd(UiCommand::SpeakText { text }),
                    )
                }));
            center_col = center_col.child(messages_list);
        }

        let is_focused = self.composer.focus_handle().is_focused(window);
        let composer_el = self.composer.render(
            ComposerProps {
                is_streaming: streaming,
                tools_enabled: self.tools_enabled,
                verify_enabled: self.verify_enabled,
                is_focused,
            },
            &self.fonts,
            theme,
            cx,
            |this, window| {
                window.focus(this.composer.focus_handle());
            },
            |this, event, _, cx| {
                let can_submit = !this.is_streaming() && this.active_conversation.is_some();
                if let Some(ComposerAction::Submit(text)) =
                    this.composer.handle_key_down(event, can_submit, cx)
                    && let Some(cid) = this.active_conversation
                {
                    this.action_banner_error = None;
                    this.send_cmd(UiCommand::SendMessage {
                        conversation_id: cid,
                        text,
                    });
                } else if event.keystroke.key == "enter"
                    && !event.keystroke.modifiers.shift
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && this.active_conversation.is_none()
                    && !this.composer.text().trim().is_empty()
                {
                    this.action_banner_error =
                        Some("Wait for conversation hydration before sending.".to_owned());
                }
                cx.notify();
            },
            |this, _, cx| {
                this.dispatch_submit_or_stop();
                cx.notify();
            },
            |this, cx| {
                this.tools_enabled = !this.tools_enabled;
                this.send_cmd(UiCommand::SetToolsEnabled(this.tools_enabled));
                cx.notify();
            },
            |this, cx| {
                this.verify_enabled = !this.verify_enabled;
                this.send_cmd(UiCommand::SetVerificationEnabled(this.verify_enabled));
                cx.notify();
            },
        );
        center_col.child(composer_el)
    }
}
