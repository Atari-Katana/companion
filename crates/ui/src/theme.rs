//! Cohesive dark desktop color palette and typography application helpers.
//!
//! 1. Responsibility: Centralizes colors, surfaces, status indicators, and font styling helpers.
//! 2. Why it exists: Ensures visual consistency across chat, diagnostics, and progress windows.
//! 3. Architectural boundaries: UI theme definitions; depends only on `gpui` and `dreadnought-core`.
//! 4. Dependencies: `gpui`, `dreadnought-core`.
//! 5. Relationships: Used by all GPUI views in `crates/ui`.

use dreadnought_core::FontRole;
use gpui::{Div, FontWeight, Hsla, SharedString, Styled, px, relative, rgb};

use crate::typography::FontManager;

/// Dark desktop color palette for `dreadnought-chat`.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    /// Primary background canvas.
    pub bg_canvas: Hsla,
    /// Sidebar and header surface.
    pub bg_panel: Hsla,
    /// Elevated card surface.
    pub bg_card: Hsla,
    /// User message accent card.
    pub bg_user: Hsla,
    /// Collapsible reasoning trace surface.
    pub bg_reasoning: Hsla,
    /// Fenced code block surface.
    pub bg_code: Hsla,
    /// Subtle hairline border.
    pub border: Hsla,
    /// Primary readable text.
    pub text_primary: Hsla,
    /// Secondary muted text.
    pub text_muted: Hsla,
    /// Interactive accent blue.
    pub accent: Hsla,
    /// Healthy green dot.
    pub success: Hsla,
    /// Warning amber.
    pub warning: Hsla,
    /// Error / cancel red.
    pub danger: Hsla,
}

impl Default for ThemeColors {
    fn default() -> Self {
        Self {
            bg_canvas: rgb(0x111318).into(),
            bg_panel: rgb(0x181b22).into(),
            bg_card: rgb(0x1f242e).into(),
            bg_user: rgb(0x1d3452).into(),
            bg_reasoning: rgb(0x171a21).into(),
            bg_code: rgb(0x0c0e12).into(),
            border: rgb(0x2c3340).into(),
            text_primary: rgb(0xe6ebf5).into(),
            text_muted: rgb(0x94a0b8).into(),
            accent: rgb(0x5b9cff).into(),
            success: rgb(0x3ecf8e).into(),
            warning: rgb(0xf5a623).into(),
            danger: rgb(0xf05d5e).into(),
        }
    }
}

/// Applies a resolved [`FontRole`] from [`FontManager`] onto a GPUI styled element.
pub fn apply_font_role(div: Div, fonts: &FontManager, role: FontRole) -> Div {
    let resolved = fonts.resolved(role);
    let mut styled = div
        .text_size(px(resolved.size_px))
        .font_weight(FontWeight(resolved.weight))
        .line_height(relative(resolved.line_height));
    if let Some(family) = &resolved.effective_family {
        styled = styled.font_family(SharedString::from(family.clone()));
    }
    styled
}
