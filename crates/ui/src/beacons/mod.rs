//! Attention Beacons GPUI components (§4.14F): Rail, Drawer, Toast, and Rules/Salience Settings.
//!
//! 1. Responsibility: Re-exports stateless GPUI renderers for the Attention Beacons UI surface.
//! 2. Why it exists: Keeps each Beacon UI surface focused and well under the 500-line ceiling.
//! 3. Architectural boundaries: Pure GPUI presentation layer; communicates mutations via `UiCommand`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered by `crates/ui/src/layout/{inspector,status_footer}.rs` and `crates/ui/src/chat/stage.rs`.

mod cards;
pub mod drawer;
pub mod rail;
pub mod settings;
pub mod toast;

use companion_core::BeaconSeverity;
use gpui::Hsla;

use crate::theme::ThemeColors;

pub use drawer::{BeaconDrawerCallbacks, BeaconDrawerProps, BeaconFilterTab, render_beacon_drawer};
pub use rail::{BeaconRailProps, render_beacon_rail};
pub use settings::{BeaconSettingsCallbacks, BeaconSettingsProps, render_beacon_settings};
pub use toast::render_beacon_toast;

pub(crate) fn severity_color(severity: BeaconSeverity, theme: &ThemeColors) -> Hsla {
    match severity {
        BeaconSeverity::Ambient => theme.text_muted,
        BeaconSeverity::Advisory => theme.accent,
        BeaconSeverity::Actionable => theme.success,
        BeaconSeverity::Urgent => theme.warning,
        BeaconSeverity::Critical => theme.danger,
    }
}
