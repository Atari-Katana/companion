//! Keyboard-driven chat prompt composer with Send/Stop controls and clipboard paste.
//!
//! 1. Responsibility: Captures keyboard text input, Enter/Shift+Enter, Backspace, Paste, and Cancel.
//! 2. Why it exists: Gives users responsive desktop text entry inside GPUI without blocking rendering.
//! 3. Architectural boundaries: UI input component; does not touch network or SQLite directly.
//! 4. Dependencies: `gpui`, `dreadnought-core`, `crate::{theme,typography}`.
//! 5. Relationships: Embedded inside `ChatWorkspaceView` (`chat/view.rs`).

use dreadnought_core::FontRole;
use gpui::{Context, FocusHandle, KeyDownEvent, SharedString, Window, div, prelude::*};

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
        cx: &App,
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

    /// Renders the composer bar with keyboard focus, draft preview, and Send/Stop button.
    pub fn render<V: 'static>(
        &self,
        is_streaming: bool,
        fonts: &FontManager,
        theme: &ThemeColors,
        cx: &mut Context<V>,
        on_key: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) + 'static,
        on_button: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> impl IntoElement {
        let display_text: SharedString = if self.text.is_empty() {
            "Message Dreadnought... (Enter to send, Shift+Enter for newline)".into()
        } else {
            self.text.clone().into()
        };
        let text_color = if self.text.is_empty() {
            theme.text_muted
        } else {
            theme.text_primary
        };
        let btn_label = if is_streaming { "Stop" } else { "Send" };
        let btn_bg = if is_streaming {
            theme.danger
        } else {
            theme.accent
        };

        div()
            .flex()
            .items_end()
            .gap_3()
            .p_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.bg_panel)
            .child(
                div()
                    .id("chat-composer-input")
                    .track_focus(&self.focus_handle)
                    .on_key_down(cx.listener(on_key))
                    .flex_1()
                    .min_h_10()
                    .max_h_32()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_card)
                    .overflow_y_scroll()
                    .child(
                        apply_font_role(div(), fonts, FontRole::ChatBody)
                            .text_color(text_color)
                            .child(display_text),
                    ),
            )
            .child(
                div()
                    .id("chat-composer-action-btn")
                    .px_4()
                    .py_2()
                    .rounded_md()
                    .bg(btn_bg)
                    .cursor_pointer()
                    .text_color(theme.bg_code)
                    .on_click(cx.listener(move |this, _, window, cx| on_button(this, window, cx)))
                    .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(btn_label)),
            )
    }
}

use gpui::App;
