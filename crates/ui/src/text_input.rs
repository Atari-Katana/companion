//! Reusable single-line GPUI text input component for Inspector forms and inline editors.
//!
//! 1. Responsibility: Renders focusable single-line inputs with placeholder, caret, and cursor editing.
//! 2. Why it exists: Replaces stubbed hardcoded buttons across Personas, Calendar, and Threads (`ISS-028`).
//! 3. Architectural boundaries: Reusable UI widget in `crates/ui` backed by `text_edit::TextBuffer`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{text_edit,theme,typography}`.
//! 5. Relationships: Owned by `ChatWorkspaceView` and passed into inspector panel renderers.

use companion_core::FontRole;
use gpui::{
    Context, FocusHandle, KeyDownEvent, MouseButton, SharedString, Stateful, Window, div,
    prelude::*,
};

use crate::text_edit::{TextBuffer, TextKeyOutcome};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Reusable single-line interactive GPUI text input.
pub struct UiTextInput {
    id: SharedString,
    placeholder: String,
    buffer: TextBuffer,
    focus_handle: FocusHandle,
}

impl UiTextInput {
    /// Creates a new [`UiTextInput`] with a dedicated [`FocusHandle`].
    #[must_use]
    pub fn new(
        id: impl Into<SharedString>,
        placeholder: impl Into<String>,
        focus_handle: FocusHandle,
    ) -> Self {
        Self {
            id: id.into(),
            placeholder: placeholder.into(),
            buffer: TextBuffer::new(),
            focus_handle,
        }
    }

    /// Returns a reference to the input's [`FocusHandle`].
    #[must_use]
    pub const fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Returns the current text value.
    #[must_use]
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// Sets the text value and moves the cursor to the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.buffer.set_text(text);
    }

    /// Clears the text value.
    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    /// Handles a GPUI key-down event in single-line mode.
    pub fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &gpui::App) -> TextKeyOutcome {
        self.buffer.handle_key_down(event, false, cx)
    }

    /// Renders the focusable single-line input element with placeholder and focus highlight.
    pub fn render<V: 'static>(
        &self,
        window: &Window,
        fonts: &FontManager,
        theme: &ThemeColors,
        cx: &mut Context<V>,
        on_focus: impl Fn(&mut V, &mut Window) + 'static,
        on_key: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) + 'static,
    ) -> Stateful<gpui::Div> {
        let focused = self.focus_handle.is_focused(window);
        let empty = self.buffer.text().is_empty();
        let display = if empty && !focused {
            self.placeholder.clone()
        } else if empty && focused {
            "|".to_owned()
        } else {
            self.buffer.display_text(focused)
        };
        let fg = if empty && !focused {
            theme.text_muted
        } else {
            theme.text_primary
        };

        div()
            .id(self.id.clone())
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
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(if focused { theme.accent } else { theme.border })
            .bg(if self.buffer.is_selected_all() && focused {
                theme.bg_user
            } else {
                theme.bg_sheet
            })
            .cursor_text()
            .child(
                apply_font_role(div(), fonts, FontRole::GeneralUi)
                    .text_xs()
                    .text_color(fg)
                    .min_w_0()
                    .child(SharedString::from(display)),
            )
    }
}
