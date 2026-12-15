//! Diagnostics inspector panel for Heartbeat telemetry, Typography warnings, and GPU specs.
//!
//! 1. Responsibility: Renders live heartbeat subscriber metrics, 5-role font resolution, and GPU info.
//! 2. Why it exists: Gives users and engineers immediate observability into background health.
//! 3. Architectural boundaries: Stateless panel builder invoked from `ChatWorkspaceView`.
//! 4. Dependencies: `gpui`, `companion-{core,heartbeat}`, `crate::{theme,typography}`.
//! 5. Relationships: Toggled in `crates/ui/src/chat/view.rs`.

use companion_core::FontRole;
use companion_heartbeat::HeartbeatDiagnostics;
use gpui::{Context, Div, GpuSpecs, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Renders the collapsible diagnostics panel inside the main workspace.
pub fn render_diagnostics_panel<V: 'static>(
    hb: &HeartbeatDiagnostics,
    fonts: &FontManager,
    gpu_specs: Option<&GpuSpecs>,
    platform_label: &str,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_reload_fonts: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Div {
    let gpu_line = match gpu_specs {
        Some(g) => format!(
            "GPUI GPU: {} | Driver: {} ({}) | Software emulated: {}",
            g.device_name, g.driver_name, g.driver_info, g.is_software_emulated
        ),
        None => format!("GPUI Platform: {platform_label} (headless/no GPU specs)"),
    };

    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .min_w_0()
                        .text_color(theme.text_primary)
                        .child(format!(
                            "Heartbeat tick #{} | Subs: {} | Fonts: {}",
                            hb.tick_seq,
                            hb.subscribers.len(),
                            fonts.loaded_user_files()
                        )),
                )
                .child(
                    div()
                        .id("reload-fonts-btn")
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| on_reload_fonts(this, cx)))
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .child("Reload Fonts & Probe"),
                        ),
                ),
        )
        .child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .min_w_0()
                .text_color(theme.text_muted)
                .child(gpu_line),
        );

    for sub in &hb.subscribers {
        let last_ms = sub
            .last_duration_ms
            .map(|d| format!("{d}ms"))
            .unwrap_or_else(|| "-".to_owned());
        panel = panel.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .min_w_0()
                .text_color(
                    if sub.error_count + sub.timeout_count + sub.panic_count > 0 {
                        theme.warning
                    } else {
                        theme.text_muted
                    },
                )
                .child(format!(
                    "  [{}] cadence={}ms runs={} last={} avg={:.1}ms err={} to={} panic={} skip={}",
                    sub.id,
                    sub.cadence_ms,
                    sub.run_count,
                    last_ms,
                    sub.avg_duration_ms,
                    sub.error_count,
                    sub.timeout_count,
                    sub.panic_count,
                    sub.overlap_skip_count
                )),
        );
    }

    if !fonts.warnings().is_empty() {
        for warn in fonts.warnings().iter().take(4) {
            panel = panel.child(
                apply_font_role(div(), fonts, FontRole::Monospace)
                    .min_w_0()
                    .text_color(theme.warning)
                    .child(format!("Font warning: {warn}")),
            );
        }
        if fonts.warnings().len() > 4 {
            panel = panel.child(
                apply_font_role(div(), fonts, FontRole::Monospace)
                    .min_w_0()
                    .text_color(theme.text_muted)
                    .child(format!(
                        "+{} more font warnings",
                        fonts.warnings().len() - 4
                    )),
            );
        }
    }

    panel
}
