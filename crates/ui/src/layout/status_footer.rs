//! Bottom Telemetry Strip (`30px`) for Dreadnought health, GPU specs, Emotion, Beacons, and Heartbeat.
//!
//! 1. Responsibility: Presents continuous operational awareness in a single calm bottom bar.
//! 2. Why it exists: Frees the top workspace stage from crowded diagnostic badges and button rows.
//! 3. Architectural boundaries: Stateless GPUI bar delegating Beacon Rail clicks to parent view.
//! 4. Dependencies: `gpui`, `companion-{core,heartbeat}`, `crate::{beacons,theme,typography}`.
//! 5. Relationships: Rendered at the bottom edge of `ChatWorkspaceView::render`.

use companion_core::{Beacon, BeaconSeverity, BeaconState, EngineHealthState, FontRole};
use companion_heartbeat::HeartbeatDiagnostics;
use gpui::{Context, Div, GpuSpecs, div, prelude::*, px};

use crate::beacons::{BeaconRailProps, render_beacon_rail};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Read-only view model driving [`render_status_footer`].
pub struct StatusFooterProps<'a> {
    /// Current Dreadnought inference engine health status.
    pub engine_state: EngineHealthState,
    /// Active served model identifier, if reported by Dreadnought.
    pub engine_model: Option<&'a str>,
    /// Most recent observed Dreadnought latency in milliseconds.
    pub engine_latency_ms: Option<u64>,
    /// Detected GPUI rendering adapter metadata.
    pub gpu_specs: Option<&'a GpuSpecs>,
    /// Fallback OS/platform label when GPU specs are absent (e.g. headless tests).
    pub platform_label: &'a str,
    /// Active persona name.
    pub persona_name: &'a str,
    /// Natural-language dominant emotion label, if initialized.
    pub emotion_summary: Option<&'a str>,
    /// Count of Engram facts stored for the active persona.
    pub fact_count: usize,
    /// Active persona-visible Attention Beacons.
    pub beacons: &'a [Beacon],
    /// Whether the Beacons Inspector pane is open.
    pub beacons_open: bool,
    /// Focus Mode / Quiet Hours flag.
    pub focus_mode: bool,
    /// Reduced-motion flag suppressing Beacon pulse border.
    pub reduced_motion: bool,
    /// Highlight pulse active for newly arrived `Actionable+` beacons.
    pub beacon_pulse: bool,
    /// Latest Heartbeat scheduler diagnostics snapshot.
    pub heartbeat: &'a HeartbeatDiagnostics,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active color palette.
    pub theme: &'a ThemeColors,
}

/// Renders the persistent `30px` Bottom Telemetry Strip.
pub fn render_status_footer<V: 'static>(
    props: StatusFooterProps<'_>,
    cx: &mut Context<V>,
    on_toggle_beacons: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Div {
    let theme = props.theme;
    let fonts = props.fonts;

    let (health_label, health_color) = match props.engine_state {
        EngineHealthState::Healthy => ("Connected", theme.success),
        EngineHealthState::Unavailable => ("Unavailable", theme.warning),
        EngineHealthState::Unreachable => ("Unreachable", theme.danger),
        EngineHealthState::Unknown => ("Checking", theme.text_muted),
    };
    let model = props.engine_model.unwrap_or("Auto");
    let latency = props
        .engine_latency_ms
        .map(|ms| format!(" · {ms}ms"))
        .unwrap_or_default();
    let gpu_label = props.gpu_specs.map_or_else(
        || props.platform_label.to_owned(),
        |g| g.device_name.clone(),
    );

    let emotion_part = props
        .emotion_summary
        .map(|e| format!(" · {e}"))
        .unwrap_or_default();
    let persona_line = format!(
        "{}{} · {} facts",
        props.persona_name, emotion_part, props.fact_count
    );

    let active_beacons: Vec<&Beacon> = props
        .beacons
        .iter()
        .filter(|b| b.state == BeaconState::Active)
        .collect();
    let highest_sev: Option<BeaconSeverity> = active_beacons.iter().map(|b| b.severity).max();

    let hb_line = format!(
        "HB #{} · {} subs",
        props.heartbeat.tick_seq,
        props.heartbeat.subscribers.len()
    );

    div()
        .w_full()
        .min_h(px(30.0))
        .px_3()
        .py_1()
        .bg(theme.bg_rail)
        .border_t_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().size_2().rounded_full().bg(health_color))
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_xs()
                        .text_color(theme.text_primary)
                        .child(format!("Dreadnought {health_label} · {model}{latency}")),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .text_xs()
                        .text_color(theme.text_muted)
                        .child(format!("| {gpu_label}")),
                ),
        )
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .text_xs()
                .text_color(theme.text_muted)
                .child(persona_line),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(render_beacon_rail(
                    BeaconRailProps {
                        active_count: active_beacons.len(),
                        highest_severity: highest_sev,
                        focus_mode: props.focus_mode,
                        pulse_active: props.beacon_pulse,
                        reduced_motion: props.reduced_motion,
                        drawer_open: props.beacons_open,
                        fonts,
                        theme,
                    },
                    cx,
                    on_toggle_beacons,
                ))
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_xs()
                        .text_color(theme.text_muted)
                        .child(hb_line),
                ),
        )
}
