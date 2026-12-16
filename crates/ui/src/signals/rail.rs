//! Persistent low-noise Signal Rail indicator pill rendered inside the bottom telemetry strip.
//!
//! 1. Responsibility: Shows active signal count, max severity color/badge, Focus Mode tag, and Drawer toggle.
//! 2. Why it exists: Gives constant ambient situational awareness without modal interruption.
//! 3. Architectural boundaries: Stateless GPUI helper; triggers callback on click.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/layout/status_footer.rs::render_status_footer`.

use companion_core::{FontRole, SignalSeverity};
use gpui::{Context, Stateful, div, prelude::*};

use crate::signals::severity_color;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// View properties driving [`render_signal_rail`].
pub struct SignalRailProps<'a> {
    /// Count of currently active signals visible in scope.
    pub active_count: usize,
    /// Highest severity among active signals, if any.
    pub highest_severity: Option<SignalSeverity>,
    /// Whether Focus Mode / Quiet Hours suppression is currently enabled.
    pub focus_mode: bool,
    /// Subtle visual highlight when new `Actionable+` signals arrived.
    pub pulse_active: bool,
    /// User preference disabling motion/pulse highlights.
    pub reduced_motion: bool,
    /// Whether the Signal Drawer is currently open.
    pub drawer_open: bool,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Renders the Signal Rail toggle pill for the bottom telemetry strip (`Ctrl+Shift+B`).
pub fn render_signal_rail<V: 'static>(
    props: SignalRailProps<'_>,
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
            .is_some_and(|s| s >= SignalSeverity::Actionable);

    div()
        .id("signal-rail-btn")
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
                "Signals ({}){sev_tag}{focus_tag}",
                props.active_count
            )),
        )
}
