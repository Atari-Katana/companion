//! Late Victorian vintage parchment and sepia ink theme palette and typography helpers.
//!
//! 1. Responsibility: Defines canonical hex tokens, `ThemeMode`, `ThemeColors`, and `apply_font_role`.
//! 2. Why it exists: Enforces a cohesive aged-parchment, warm-vellum, and burnished-bronze aesthetic.
//! 3. Architectural boundaries: Pure UI theme definitions; depends only on `gpui` and `companion-core`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::typography::FontManager`.
//! 5. Relationships: Shared across all GPUI views, primitives, layout chrome, and panels in `crates/ui`.

use companion_core::FontRole;
use gpui::{BoxShadow, Div, FontWeight, Hsla, SharedString, Styled, point, px, relative, rgb};

use crate::typography::FontManager;

/// Primary Background (Aged Cream Parchment): `#F5EFE0`.
pub const HEX_AGED_CREAM_PARCHMENT: u32 = 0xf5efe0;
/// Secondary Background / Cards & Modals (Warm Vellum): `#EFE6D2`.
pub const HEX_WARM_VELLUM: u32 = 0xefe6d2;
/// Elevated Surfaces / Hover States & Contrast Ink (Antique Ivory): `#FAF6EC`.
pub const HEX_ANTIQUE_IVORY: u32 = 0xfaf6ec;
/// Primary Text & Headings (Deep Sepia Charcoal): `#231E18`.
pub const HEX_DEEP_SEPIA_CHARCOAL: u32 = 0x231e18;
/// Secondary / Muted Text (Faded Ink): `#5E5343`.
pub const HEX_FADED_INK: u32 = 0x5e5343;
/// Primary Accent / Borders & Filigree (Burnished Bronze): `#8C7756`.
pub const HEX_BURNISHED_BRONZE: u32 = 0x8c7756;
/// Secondary Accent / Interactive Highlights (Antique Brass): `#A8916A`.
pub const HEX_ANTIQUE_BRASS: u32 = 0xa8916a;
/// Subtle Dividers & Input Borders (Weathered Taupe): `#C9BCA4`.
pub const HEX_WEATHERED_TAUPE: u32 = 0xc9bca4;

/// Unified visual theme mode for the Companion workbench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    /// Late Victorian aged cream parchment, warm vellum, deep sepia ink, and burnished bronze.
    #[default]
    VictorianParchment,
}

impl ThemeMode {
    /// Human-readable theme name for display in diagnostics and tests.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::VictorianParchment => "Victorian Parchment",
        }
    }
}

/// Complete semantic color palette resolved from the Victorian Parchment token set.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    /// Main canvas background (`--bg-primary`, `#F5EFE0`).
    pub bg_canvas: Hsla,
    /// Antique Ivory elevated surface & active tab/sheet highlight (`#FAF6EC`).
    pub bg_sheet: Hsla,
    /// Warm Vellum vertical rail & footer strip (`--bg-secondary`, `#EFE6D2`).
    pub bg_rail: Hsla,
    /// Warm Vellum panel & inspector background (`--bg-secondary`, `#EFE6D2`).
    pub bg_panel: Hsla,
    /// Warm Vellum card, modal & dock background (`--bg-secondary`, `#EFE6D2`).
    pub bg_card: Hsla,
    /// Warm Vellum user chat capsule (`#EFE6D2`).
    pub bg_user: Hsla,
    /// Warm Vellum separated reasoning block (`#EFE6D2`).
    pub bg_reasoning: Hsla,
    /// Warm Vellum framed code block surface (`#EFE6D2`).
    pub bg_code: Hsla,
    /// Subtle hairline divider & input border (`--border-color`, `#C9BCA4`).
    pub border: Hsla,
    /// Burnished Bronze framing border & active filigree (`#8C7756`).
    pub border_strong: Hsla,
    /// Primary text & headings (`--text-primary`, Deep Sepia Charcoal `#231E18`).
    pub text_primary: Hsla,
    /// Secondary / muted metadata text (`--text-secondary`, Faded Ink `#5E5343`).
    pub text_muted: Hsla,
    /// High-contrast Antique Ivory ink on Bronze/Brass/semantic fills (`#FAF6EC`).
    pub text_on_accent: Hsla,
    /// Deep Sepia Charcoal ink rendered inside Warm Vellum code blocks (`#231E18`).
    pub text_on_code: Hsla,
    /// Primary Accent — Burnished Bronze (`--accent-primary`, `#8C7756`).
    pub accent: Hsla,
    /// Secondary Accent / Hover Highlight — Antique Brass (`#A8916A`).
    pub accent_secondary: Hsla,
    /// Archival sage green semantic success indicator.
    pub success: Hsla,
    /// Archival ochre amber semantic advisory indicator.
    pub warning: Hsla,
    /// Archival venetian crimson semantic danger indicator.
    pub danger: Hsla,
    /// Muted Depth Shadow (`rgba(35, 30, 24, 0.12)`).
    pub shadow: Hsla,
}

impl Default for ThemeColors {
    fn default() -> Self {
        Self::victorian_parchment()
    }
}

impl ThemeColors {
    /// Resolves the palette for the requested [`ThemeMode`].
    #[must_use]
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::VictorianParchment => Self::victorian_parchment(),
        }
    }

    /// Constructs the Late Victorian vintage parchment & sepia ink color palette.
    #[must_use]
    pub fn victorian_parchment() -> Self {
        let shadow: Hsla = rgb(HEX_DEEP_SEPIA_CHARCOAL).into();
        Self {
            bg_canvas: rgb(HEX_AGED_CREAM_PARCHMENT).into(),
            bg_sheet: rgb(HEX_ANTIQUE_IVORY).into(),
            bg_rail: rgb(HEX_WARM_VELLUM).into(),
            bg_panel: rgb(HEX_WARM_VELLUM).into(),
            bg_card: rgb(HEX_WARM_VELLUM).into(),
            bg_user: rgb(HEX_WARM_VELLUM).into(),
            bg_reasoning: rgb(HEX_WARM_VELLUM).into(),
            bg_code: rgb(HEX_WARM_VELLUM).into(),
            border: rgb(HEX_WEATHERED_TAUPE).into(),
            border_strong: rgb(HEX_BURNISHED_BRONZE).into(),
            text_primary: rgb(HEX_DEEP_SEPIA_CHARCOAL).into(),
            text_muted: rgb(HEX_FADED_INK).into(),
            text_on_accent: rgb(HEX_ANTIQUE_IVORY).into(),
            text_on_code: rgb(HEX_DEEP_SEPIA_CHARCOAL).into(),
            accent: rgb(HEX_BURNISHED_BRONZE).into(),
            accent_secondary: rgb(HEX_ANTIQUE_BRASS).into(),
            success: rgb(0x4f6a4a).into(),
            warning: rgb(0x9a6b2f).into(),
            danger: rgb(0x8c3b32).into(),
            shadow: shadow.opacity(0.12),
        }
    }

    /// Returns a subtle muted depth box-shadow (`rgba(35, 30, 24, 0.12)`) for elevated frames.
    #[must_use]
    pub fn card_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.shadow,
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(8.0),
            spread_radius: px(0.0),
        }]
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
