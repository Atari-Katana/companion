//! Floating editorial composer dock with inline Tools/Verify mode chips and Send/Stop button.
//!
//! 1. Responsibility: Captures keyboard cursor editing, Enter/Shift+Enter, Paste/Copy, and renders the dock.
//! 2. Why it exists: Gives users a clean centered studio prompt box with inline agentic toggles.
//! 3. Architectural boundaries: UI input component backed by `text_edit::TextBuffer`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{primitives,text_edit,theme,typography}`.
//! 5. Relationships: Embedded at the bottom of the center editorial column in `chat/stage.rs`.

use companion_core::FontRole;
use gpui::{
    Context, FocusHandle, KeyDownEvent, MouseButton, SharedString, Window, div, prelude::*, px,
};

use crate::primitives::{ButtonTone, ui_button, ui_chip};
use crate::text_edit::{TextBuffer, TextKeyOutcome};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Action emitted by the composer on submit or cancel click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerAction {
    /// User pressed Enter or clicked Send with non-empty text.
    Submit(String),
    /// User clicked Stop while streaming.
    Stop,
}

/// View state passed into [`ChatComposer::render`].
#[derive(Debug, Clone, Copy)]
pub struct ComposerProps {
    /// Whether an assistant turn is currently streaming.
    pub is_streaming: bool,
    /// Whether Rig agent tool calling is enabled for turns.
    pub tools_enabled: bool,
    /// Whether Chain of Verification is enabled for turns.
    pub verify_enabled: bool,
    /// Whether the composer input currently holds keyboard focus.
    pub is_focused: bool,
}

/// Interactive GPUI text composer state.
pub struct ChatComposer {
    buffer: TextBuffer,
    focus_handle: FocusHandle,
}

impl ChatComposer {
    /// Creates a new composer bound to a fresh [`FocusHandle`].
    #[must_use]
    pub fn new(focus_handle: FocusHandle) -> Self {
        Self {
            buffer: TextBuffer::new(),
            focus_handle,
        }
    }

    /// Returns a reference to the composer's [`FocusHandle`].
    #[must_use]
    pub const fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Returns current draft text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// Sets draft text programmatically and moves cursor to end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.buffer.set_text(text);
    }

    /// Takes and clears non-empty trimmed text if ready to submit.
    pub fn take_submit_text(&mut self) -> Option<String> {
        let trimmed = self.buffer.text().trim().to_owned();
        if trimmed.is_empty() {
            return None;
        }
        self.buffer.clear();
        Some(trimmed)
    }

    /// Processes a GPUI [`KeyDownEvent`]. Submits ONLY when `can_submit` is true (`!is_streaming && hydrated`).
    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        can_submit: bool,
        cx: &gpui::App,
    ) -> Option<ComposerAction> {
        match self.buffer.handle_key_down(event, true, cx) {
            TextKeyOutcome::Submit if can_submit => {
                self.take_submit_text().map(ComposerAction::Submit)
            }
            _ => None,
        }
    }

    /// Renders the centered floating composer dock with focus border, conditional caret, and bounded scroll.
    #[allow(clippy::too_many_arguments)]
    pub fn render<V: 'static>(
        &self,
        props: ComposerProps,
        fonts: &FontManager,
        theme: &ThemeColors,
        cx: &mut Context<V>,
        on_focus: impl Fn(&mut V, &mut Window) + 'static,
        on_key: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) + 'static,
        on_button: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_toggle_tools: impl Fn(&mut V, &mut Context<V>) + 'static,
        on_toggle_verify: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> impl IntoElement {
        let is_empty = self.buffer.text().is_empty();
        let display_text = if is_empty && !props.is_focused {
            "Write a message to Companion... (Enter to send, Shift+Enter for newline)".to_owned()
        } else if is_empty && props.is_focused {
            "|".to_owned()
        } else {
            self.buffer.display_text(props.is_focused)
        };
        let text_color = if is_empty && !props.is_focused {
            theme.text_muted
        } else {
            theme.text_primary
        };

        let (btn_label, btn_tone) = if props.is_streaming {
            ("Stop Generation", ButtonTone::Danger)
        } else {
            ("Send Message", ButtonTone::Primary)
        };

        let input_area = div()
            .id("chat-composer-input")
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    on_focus(this, window);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(on_key))
            .w_full()
            .min_w_0()
            .min_h(px(46.0))
            .max_h(px(160.0))
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(if props.is_focused {
                theme.accent
            } else {
                theme.border
            })
            .bg(if self.buffer.is_selected_all() && props.is_focused {
                theme.bg_user
            } else {
                theme.bg_sheet
            })
            .cursor_text()
            .child(
                apply_font_role(div(), fonts, FontRole::ChatBody)
                    .min_w_0()
                    .text_color(text_color)
                    .child(SharedString::from(display_text)),
            );

        let mode_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        ui_chip(
                            "composer-tools-chip",
                            if props.tools_enabled {
                                "Tools: ON"
                            } else {
                                "Tools: OFF"
                            },
                            props.tools_enabled,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| on_toggle_tools(this, cx))),
                    )
                    .child(
                        ui_chip(
                            "composer-verify-chip",
                            if props.verify_enabled {
                                "Verify: ON"
                            } else {
                                "Verify: OFF"
                            },
                            props.verify_enabled,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| on_toggle_verify(this, cx))),
                    ),
            )
            .child(
                ui_button("composer-submit-btn", btn_label, btn_tone, theme)
                    .on_click(cx.listener(move |this, _, window, cx| on_button(this, window, cx))),
            );

        div()
            .w_full()
            .px_4()
            .pb_3()
            .pt_1()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(820.0))
                    .rounded_xl()
                    .border_1()
                    .border_color(if props.is_focused {
                        theme.accent
                    } else {
                        theme.border_strong
                    })
                    .bg(theme.bg_card)
                    .shadow(theme.card_shadow())
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(input_area)
                    .child(mode_row),
            )
    }
}
