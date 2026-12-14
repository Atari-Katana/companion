//! Reusable Victorian Parchment UI primitives for buttons, chips, eyebrows, and pills.
//!
//! 1. Responsibility: Provides contrast-verified button, toggle chip, badge, and heading helpers.
//! 2. Why it exists: Eliminates inconsistent ad-hoc button colors across chat, rail, and inspectors.
//! 3. Architectural boundaries: Stateless GPUI element builders depending only on `gpui` and `theme`.
//! 4. Dependencies: `gpui`, `crate::theme::ThemeColors`.
//! 5. Relationships: Shared across `layout/`, `chat/`, `beacons/`, `calendar/`, and inspector panels.

use gpui::{
    Div, ElementId, FontWeight, Hsla, InteractiveElement, ParentElement, SharedString, Stateful,
    Styled, div,
};

use crate::theme::ThemeColors;

/// Semantic tone controlling fill, ink, and border contrast of a button or status pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    /// Burnished Bronze (`#8C7756`) primary fill with Antique Ivory (`#FAF6EC`) text.
    Primary,
    /// Warm Vellum (`#EFE6D2`) surface with Burnished Bronze (`#8C7756`) border & Deep Sepia ink.
    Secondary,
    /// Low-emphasis Warm Vellum control with Weathered Taupe (`#C9BCA4`) border & Faded Ink text.
    Ghost,
    /// Archival sage completion/accept action fill with Antique Ivory text.
    Success,
    /// Archival ochre advisory/defer action fill with Antique Ivory text.
    Warning,
    /// Archival crimson destructive/critical action fill with Antique Ivory text.
    Danger,
}

/// Resolves `(background, foreground, border)` colors for a [`ButtonTone`].
#[must_use]
pub fn tone_colors(tone: ButtonTone, theme: &ThemeColors) -> (Hsla, Hsla, Hsla) {
    match tone {
        ButtonTone::Primary => (theme.accent, theme.text_on_accent, theme.accent),
        ButtonTone::Secondary => (theme.bg_card, theme.text_primary, theme.border_strong),
        ButtonTone::Ghost => (theme.bg_panel, theme.text_muted, theme.border),
        ButtonTone::Success => (theme.success, theme.text_on_accent, theme.success),
        ButtonTone::Warning => (theme.warning, theme.text_on_accent, theme.warning),
        ButtonTone::Danger => (theme.danger, theme.text_on_accent, theme.danger),
    }
}

/// Builds a compact contrast-safe button element with Brass/Ivory hover feedback.
pub fn ui_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: ButtonTone,
    theme: &ThemeColors,
) -> Stateful<Div> {
    let (bg, fg, border) = tone_colors(tone, theme);
    let hover_bg = match tone {
        ButtonTone::Primary => theme.accent_secondary,
        ButtonTone::Secondary | ButtonTone::Ghost => theme.bg_sheet,
        _ => bg,
    };
    let hover_border = match tone {
        ButtonTone::Primary => theme.accent_secondary,
        ButtonTone::Ghost => theme.accent,
        _ => border,
    };
    let hover_fg = match tone {
        ButtonTone::Ghost => theme.text_primary,
        _ => fg,
    };
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .bg(bg)
        .border_color(border)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .hover(move |s| {
            s.bg(hover_bg)
                .border_color(hover_border)
                .text_color(hover_fg)
        })
        .cursor_pointer()
        .child(label.into())
}

/// Builds a toggleable pill chip with Burnished Bronze active state & Antique Brass hover.
pub fn ui_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    theme: &ThemeColors,
) -> Stateful<Div> {
    let (bg, fg, border, hover_bg, hover_fg, hover_border) = if active {
        (
            theme.accent,
            theme.text_on_accent,
            theme.accent,
            theme.accent_secondary,
            theme.text_on_accent,
            theme.accent_secondary,
        )
    } else {
        (
            theme.bg_panel,
            theme.text_muted,
            theme.border,
            theme.bg_sheet,
            theme.text_primary,
            theme.accent,
        )
    };
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .bg(bg)
        .border_color(border)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .hover(move |s| {
            s.bg(hover_bg)
                .border_color(hover_border)
                .text_color(hover_fg)
        })
        .cursor_pointer()
        .child(label.into())
}

/// Renders an editorial uppercase-style section eyebrow label.
pub fn section_eyebrow(label: impl Into<SharedString>, theme: &ThemeColors) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(label.into())
}

/// Renders a non-interactive semantic status badge.
pub fn status_pill(label: impl Into<SharedString>, tone: ButtonTone, theme: &ThemeColors) -> Div {
    let (bg, fg, border) = tone_colors(tone, theme);
    div()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .bg(bg)
        .border_color(border)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}
