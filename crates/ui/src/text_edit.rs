//! Shared Unicode-safe character-indexed text editing buffer for composer and form inputs.
//!
//! 1. Responsibility: Manages text, `cursor_chars`, `selected_all`, clipboard copy/paste, and key navigation.
//! 2. Why it exists: Avoids duplicating cursor/selection/keyboard editing logic between `ChatComposer` and `UiTextInput`.
//! 3. Architectural boundaries: Pure UI text editing kernel inside `crates/ui`.
//! 4. Dependencies: `gpui::{App, ClipboardItem, KeyDownEvent}`.
//! 5. Relationships: Embedded in `chat/composer.rs` and `text_input.rs`.

use gpui::{App, ClipboardItem, KeyDownEvent};

/// Outcome returned after processing a [`KeyDownEvent`] in [`TextBuffer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKeyOutcome {
    /// Key was ignored by the text buffer (e.g. shortcut with Control/Alt/Platform).
    Ignored,
    /// Text content, cursor, or selection changed.
    Modified,
    /// User pressed un-modified Enter (or Shift+Enter in single-line mode).
    Submit,
    /// User pressed Escape.
    Cancel,
}

/// Character-indexed editable text buffer with selection-all and clipboard operations.
#[derive(Debug, Clone, Default)]
pub struct TextBuffer {
    text: String,
    cursor_chars: usize,
    selected_all: bool,
}

impl TextBuffer {
    /// Creates an empty [`TextBuffer`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            cursor_chars: 0,
            selected_all: false,
        }
    }

    /// Returns current text slice.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces buffer text and places cursor at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor_chars = self.text.chars().count();
        self.selected_all = false;
    }

    /// Clears text and resets cursor and selection.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor_chars = 0;
        self.selected_all = false;
    }

    /// Returns current cursor position in Unicode scalar values.
    #[must_use]
    pub const fn cursor_chars(&self) -> usize {
        self.cursor_chars
    }

    /// Returns whether the full buffer is currently selected (`Ctrl+A`).
    #[must_use]
    pub const fn is_selected_all(&self) -> bool {
        self.selected_all
    }

    /// Renders display text with an optional focused caret `"|"` at `cursor_chars`.
    #[must_use]
    pub fn display_text(&self, is_focused: bool) -> String {
        if !is_focused {
            return self.text.clone();
        }
        let byte_idx = self.byte_index_at_char(self.cursor_chars);
        let mut out = String::with_capacity(self.text.len() + 1);
        out.push_str(&self.text[..byte_idx]);
        out.push('|');
        out.push_str(&self.text[byte_idx..]);
        out
    }

    /// Processes a [`KeyDownEvent`] and returns a [`TextKeyOutcome`].
    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        multiline: bool,
        cx: &App,
    ) -> TextKeyOutcome {
        let ks = &event.keystroke;
        let cmd = ks.modifiers.control || ks.modifiers.platform;
        let has_mod = cmd || ks.modifiers.alt;

        if cmd && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("a") {
            self.selected_all = !self.text.is_empty();
            self.cursor_chars = self.char_len();
            return TextKeyOutcome::Modified;
        }
        if cmd && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("c") {
            if !self.text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text.clone()));
            }
            return TextKeyOutcome::Modified;
        }
        if cmd && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("v") {
            return self.paste_from_clipboard(multiline, cx);
        }
        if cmd && !ks.modifiers.alt && ks.key == "backspace" {
            self.delete_word_backward();
            return TextKeyOutcome::Modified;
        }

        match ks.key.as_str() {
            "escape" if !has_mod => {
                self.selected_all = false;
                return TextKeyOutcome::Cancel;
            }
            "enter" => {
                if has_mod {
                    return TextKeyOutcome::Ignored;
                }
                if ks.modifiers.shift && multiline {
                    self.insert_str("\n");
                    return TextKeyOutcome::Modified;
                }
                return TextKeyOutcome::Submit;
            }
            "left" if !has_mod => {
                if self.selected_all {
                    self.cursor_chars = 0;
                    self.selected_all = false;
                } else if self.cursor_chars > 0 {
                    self.cursor_chars -= 1;
                }
                return TextKeyOutcome::Modified;
            }
            "right" if !has_mod => {
                let len = self.char_len();
                if self.selected_all {
                    self.cursor_chars = len;
                    self.selected_all = false;
                } else if self.cursor_chars < len {
                    self.cursor_chars += 1;
                }
                return TextKeyOutcome::Modified;
            }
            "home" if !has_mod => {
                self.cursor_chars = 0;
                self.selected_all = false;
                return TextKeyOutcome::Modified;
            }
            "end" if !has_mod => {
                self.cursor_chars = self.char_len();
                self.selected_all = false;
                return TextKeyOutcome::Modified;
            }
            "backspace" if !has_mod => {
                self.delete_backward();
                return TextKeyOutcome::Modified;
            }
            "delete" if !has_mod => {
                self.delete_forward();
                return TextKeyOutcome::Modified;
            }
            _ => {}
        }

        if has_mod {
            return TextKeyOutcome::Ignored;
        }

        if let Some(ch) = &ks.key_char {
            let clean = sanitize_insert(ch, multiline);
            if !clean.is_empty() {
                self.insert_str(&clean);
                return TextKeyOutcome::Modified;
            }
            return TextKeyOutcome::Ignored;
        }

        if ks.key == "space" {
            self.insert_str(" ");
            return TextKeyOutcome::Modified;
        }
        if ks.key.chars().count() == 1
            && let Some(c) = ks.key.chars().next()
            && !c.is_control()
        {
            let ch = if ks.modifiers.shift {
                c.to_ascii_uppercase()
            } else {
                c
            };
            let mut buf = [0u8; 4];
            self.insert_str(ch.encode_utf8(&mut buf));
            return TextKeyOutcome::Modified;
        }

        TextKeyOutcome::Ignored
    }

    fn paste_from_clipboard(&mut self, multiline: bool, cx: &App) -> TextKeyOutcome {
        let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return TextKeyOutcome::Ignored;
        };
        let sanitized = sanitize_insert(&raw, multiline);
        if sanitized.is_empty() {
            return TextKeyOutcome::Ignored;
        }
        self.insert_str(&sanitized);
        TextKeyOutcome::Modified
    }

    fn insert_str(&mut self, s: &str) {
        if self.selected_all {
            self.text.clear();
            self.cursor_chars = 0;
            self.selected_all = false;
        }
        let idx = self.byte_index_at_char(self.cursor_chars);
        self.text.insert_str(idx, s);
        self.cursor_chars += s.chars().count();
    }

    fn delete_backward(&mut self) {
        if self.selected_all {
            self.clear();
            return;
        }
        if self.cursor_chars == 0 {
            return;
        }
        let end = self.byte_index_at_char(self.cursor_chars);
        let start = self.byte_index_at_char(self.cursor_chars - 1);
        self.text.replace_range(start..end, "");
        self.cursor_chars -= 1;
    }

    fn delete_forward(&mut self) {
        if self.selected_all {
            self.clear();
            return;
        }
        let len = self.char_len();
        if self.cursor_chars >= len {
            return;
        }
        let start = self.byte_index_at_char(self.cursor_chars);
        let end = self.byte_index_at_char(self.cursor_chars + 1);
        self.text.replace_range(start..end, "");
    }

    fn delete_word_backward(&mut self) {
        if self.selected_all {
            self.clear();
            return;
        }
        if self.cursor_chars == 0 {
            return;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let mut target = self.cursor_chars;
        while target > 0 && chars[target - 1].is_whitespace() {
            target -= 1;
        }
        while target > 0 && !chars[target - 1].is_whitespace() {
            target -= 1;
        }
        let start = self.byte_index_at_char(target);
        let end = self.byte_index_at_char(self.cursor_chars);
        self.text.replace_range(start..end, "");
        self.cursor_chars = target;
    }

    fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    fn byte_index_at_char(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(b, _)| b)
    }
}

fn sanitize_insert(raw: &str, multiline: bool) -> String {
    if multiline {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.chars().filter(|&c| c != '\r' && c != '\n').collect()
    }
}
