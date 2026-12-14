//! Floating editorial composer dock with inline Tools/Verify mode chips and Send/Stop button.
//!
//! 1. Responsibility: Captures keyboard text input, Enter/Shift+Enter, Paste, and renders the composer dock.
//! 2. Why it exists: Gives users a clean centered studio prompt box with inline agentic toggles.
//! 3. Architectural boundaries: UI input component; emits `ComposerAction` and toggle callbacks.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{primitives,theme,typography}`.
//! 5. Relationships: Embedded at the bottom of the center editorial column in `chat/view.rs`.

use companion_core::FontRole;
use gpui::{Context, FocusHandle, KeyDownEvent, SharedString, Window, div, prelude::*, px};

use crate::primitives::{ButtonTone, ui_button, ui_chip};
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
}

/// Interactive GPUI text composer state.
pub struct ChatComposer {
    text: String,
    focus_handle: FocusHandle,
}

impl ChatComposer {
    /// Creates a new composer bound to a fresh [`FocusHandle`].
    #[must_use]
    pub fn new(focus_handle: FocusHandle) -> Self {
        Self {
            text: String::new(),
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
        &self.text
    }

    /// Sets draft text programmatically (useful in tests and prompt prefill).
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    /// Takes and clears non-empty trimmed text if ready to submit.
    pub fn take_submit_text(&mut self) -> Option<String> {
        let trimmed = self.text.trim().to_owned();
        if trimmed.is_empty() {
            return None;
        }
        self.text.clear();
        Some(trimmed)
    }

    /// Processes a GPUI [`KeyDownEvent`] and optionally returns a [`ComposerAction::Submit`].
    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        is_streaming: bool,
        cx: &gpui::App,
    ) -> Option<ComposerAction> {
        let ks = &event.keystroke;
        if (ks.modifiers.control || ks.modifiers.platform) && ks.key.eq_ignore_ascii_case("v") {
            if let Some(clip) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.text.push_str(&clip);
            }
            return None;
        }
        if ks.key == "enter" {
            if ks.modifiers.shift {
                self.text.push('\n');
                return None;
            }
            if !is_streaming {
                return self.take_submit_text().map(ComposerAction::Submit);
            }
            return None;
        }
        if ks.key == "backspace" {
            self.text.pop();
            return None;
        }
        if let Some(ch) = &ks.key_char
            && !ks.modifiers.control
            && !ks.modifiers.platform
            && !ks.modifiers.alt
        {
            self.text.push_str(ch);
            return None;
        }
        if ks.key == "space" {
            self.text.push(' ');
        } else if ks.key.chars().count() == 1
            && !ks.modifiers.control
            && !ks.modifiers.platform
            && !ks.modifiers.alt
        {
            self.text.push_str(&ks.key);
        }
        None
    }

    /// Renders the centered floating composer dock with inline Tools/Verify chips and Send/Stop button.
    #[allow(clippy::too_many_arguments)]
    pub fn render<V: 'static>(
        &self,
        props: ComposerProps,
        fonts: &FontManager,
        theme: &ThemeColors,
        cx: &mut Context<V>,
        on_key: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) + 'static,
        on_button: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_toggle_tools: impl Fn(&mut V, &mut Context<V>) + 'static,
        on_toggle_verify: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> impl IntoElement {
        let display_text = if self.text.is_empty() {
            "Write a message to Companion... (Enter to send, Shift+Enter for newline)".to_owned()
        } else {
            format!("{}|", self.text)
        };
        let text_color = if self.text.is_empty() {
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
            .on_key_down(cx.listener(on_key))
            .w_full()
            .min_h(px(46.0))
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg_sheet)
            .child(
                apply_font_role(div(), fonts, FontRole::ChatBody)
                    .text_color(text_color)
                    .child(SharedString::from(display_text)),
            );

        let mode_row = div()
            .flex()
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
                    .border_color(theme.border_strong)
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
