//! Persistent low-noise Beacon Rail indicator pill rendered inside the bottom telemetry strip.
//!
//! 1. Responsibility: Shows active beacon count, max severity color/badge, Focus Mode tag, and Drawer toggle.
//! 2. Why it exists: Gives constant ambient situational awareness without modal interruption.
//! 3. Architectural boundaries: Stateless GPUI helper; triggers callback on click.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/layout/status_footer.rs::render_status_footer`.

use companion_core::{BeaconSeverity, FontRole};
use gpui::{Context, Stateful, div, prelude::*};

use crate::beacons::severity_color;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// View properties driving [`render_beacon_rail`].
pub struct BeaconRailProps<'a> {
    /// Count of currently active beacons visible in scope.
    pub active_count: usize,
    /// Highest severity among active beacons, if any.
    pub highest_severity: Option<BeaconSeverity>,
    /// Whether Focus Mode / Quiet Hours suppression is currently enabled.
    pub focus_mode: bool,
    /// Subtle visual highlight when new `Actionable+` beacons arrived.
    pub pulse_active: bool,
    /// User preference disabling motion/pulse highlights.
    pub reduced_motion: bool,
    /// Whether the Beacon Drawer is currently open.
    pub drawer_open: bool,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Renders the Beacon Rail toggle pill for the bottom telemetry strip (`Ctrl+Shift+B`).
pub fn render_beacon_rail<V: 'static>(
    props: BeaconRailProps<'_>,
    cx: &mut Context<V>,
    on_toggle_drawer: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Stateful<gpui::Div> {
    let theme = props.theme;
    let fonts = props.fonts;
    let dot_color = props
        .highest_severity
        .map_or(theme.text_muted, |s| severity_color(s, theme));
    let sev_tag = props
        .highest_severity
        .map(|s| format!(" · {}", s.label()))
        .unwrap_or_default();
    let focus_tag = if props.focus_mode { " [Focus]" } else { "" };
    let pulse_border = props.pulse_active
        && !props.reduced_motion
        && props
            .highest_severity
            .is_some_and(|s| s >= BeaconSeverity::Actionable);

    div()
        .id("beacon-rail-btn")
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(if pulse_border {
            dot_color
        } else {
            theme.border
        })
        .bg(if props.drawer_open {
            theme.accent
        } else {
            theme.bg_card
        })
        .cursor_pointer()
        .text_color(if props.drawer_open {
            theme.text_on_accent
        } else {
            theme.text_primary
        })
        .on_click(cx.listener(move |this, _, _, cx| on_toggle_drawer(this, cx)))
        .child(div().size_2().rounded_full().bg(dot_color))
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi).child(format!(
                "Beacons ({}){sev_tag}{focus_tag}",
                props.active_count
            )),
        )
}
