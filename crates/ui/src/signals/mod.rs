//! Signals GPUI components (§4.14F): Rail, Drawer, Toast, and Rules/Salience Settings.
//!
//! 1. Responsibility: Re-exports stateless GPUI renderers for the Signals UI surface.
//! 2. Why it exists: Keeps each Signal UI surface focused and well under the 500-line ceiling.
//! 3. Architectural boundaries: Pure GPUI presentation layer; communicates mutations via `UiCommand`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered by `crates/ui/src/layout/{inspector,status_footer}.rs` and `crates/ui/src/chat/stage.rs`.

mod cards;
pub mod drawer;
pub mod rail;
pub mod settings;
pub mod toast;

use companion_core::SignalSeverity;
use gpui::Hsla;

use crate::theme::ThemeColors;

pub use drawer::{SignalDrawerCallbacks, SignalDrawerProps, SignalFilterTab, render_signal_drawer};
pub use rail::{SignalRailProps, render_signal_rail};
pub use settings::{SignalSettingsCallbacks, SignalSettingsProps, render_signal_settings};
pub use toast::render_signal_toast;

pub(crate) fn severity_color(severity: SignalSeverity, theme: &ThemeColors) -> Hsla {
    match severity {
        SignalSeverity::Ambient => theme.text_muted,
        SignalSeverity::Advisory => theme.accent,
        SignalSeverity::Actionable => theme.success,
        SignalSeverity::Urgent => theme.warning,
        SignalSeverity::Critical => theme.danger,
    }
}
