//! Attention Beacon Rules, Quiet Hours, Reduced Motion & Salience Inspector panel (§4.14F).
//!
//! 1. Responsibility: Renders Quiet Hours steppers/toggles, per-kind rules, and live salience breakdown.
//! 2. Why it exists: Exposes full anti-fatigue configuration and salience debugging inside GPUI.
//! 3. Architectural boundaries: Stateless GPUI panel component emitting rule/config update callbacks.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/layout/inspector.rs` when `show_beacon_settings` is open.

use companion_core::{Beacon, BeaconRule, FontRole, QuietHoursConfig};
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// View properties driving [`render_beacon_settings`].
pub struct BeaconSettingsProps<'a> {
    /// Active Quiet Hours / Focus Mode / Reduced Motion settings.
    pub quiet_cfg: &'a QuietHoursConfig,
    /// Per-kind rule entries sorted alphabetically.
    pub rules: &'a [BeaconRule],
    /// Open beacons inspected for live salience weights.
    pub beacons: &'a [Beacon],
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Mutation callbacks wired to `UiCommand::UpdateQuietHours` and `UiCommand::UpdateBeaconRule`.
pub struct BeaconSettingsCallbacks<FQ, FR> {
    /// Persist updated [`QuietHoursConfig`].
    pub on_update_quiet: FQ,
    /// Persist updated [`BeaconRule`].
    pub on_update_rule: FR,
}

/// Renders the Beacon Rules & Salience Inspector panel cleanly inside `390px`.
pub fn render_beacon_settings<V: 'static>(
    props: BeaconSettingsProps<'_>,
    callbacks: BeaconSettingsCallbacks<
        impl Fn(&mut V, QuietHoursConfig) + Clone + 'static,
        impl Fn(&mut V, BeaconRule) + Clone + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let theme = props.theme;
    let fonts = props.fonts;
    let q = props.quiet_cfg;

    let mut toggle_qh = q.clone();
    toggle_qh.enabled = !toggle_qh.enabled;
    let mut toggle_motion = q.clone();
    toggle_motion.reduced_motion = !toggle_motion.reduced_motion;

    let mut start_dec = q.clone();
    start_dec.start_hour = (q.start_hour + 23) % 24;
    let mut start_inc = q.clone();
    start_inc.start_hour = (q.start_hour + 1) % 24;
    let mut end_dec = q.clone();
    end_dec.end_hour = (q.end_hour + 23) % 24;
    let mut end_inc = q.clone();
    end_inc.end_hour = (q.end_hour + 1) % 24;
    let mut toast_dec = q.clone();
    toast_dec.toast_timeout_secs = q.toast_timeout_secs.saturating_sub(2).clamp(1, 60);
    let mut toast_inc = q.clone();
    toast_inc.toast_timeout_secs = q.toast_timeout_secs.saturating_add(2).clamp(1, 60);

    let on_q1 = callbacks.on_update_quiet.clone();
    let on_q2 = callbacks.on_update_quiet.clone();
    let on_q3 = callbacks.on_update_quiet.clone();
    let on_q4 = callbacks.on_update_quiet.clone();
    let on_q5 = callbacks.on_update_quiet.clone();
    let on_q6 = callbacks.on_update_quiet.clone();
    let on_q7 = callbacks.on_update_quiet.clone();
    let on_q8 = callbacks.on_update_quiet;

    let global_bar = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .id("qh-enable-btn")
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(if q.enabled {
                    theme.accent
                } else {
                    theme.bg_panel
                })
                .text_color(if q.enabled {
                    theme.text_on_accent
                } else {
                    theme.text_primary
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_q1(this, toggle_qh.clone());
                    cx.notify();
                }))
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace).child(format!(
                        "Quiet ({:02}:{:02}-{:02}:{:02}): {}",
                        q.start_hour,
                        q.start_minute,
                        q.end_hour,
                        q.end_minute,
                        if q.enabled { "ON" } else { "OFF" }
                    )),
                ),
        )
        .child(stepper_btn(
            "qh-start-dec",
            "S-",
            fonts,
            theme,
            cx.listener(move |this, _, _, cx| {
                on_q3(this, start_dec.clone());
                cx.notify();
            }),
        ))
        .child(stepper_btn(
            "qh-start-inc",
            "S+",
            fonts,
            theme,
            cx.listener(move |this, _, _, cx| {
                on_q4(this, start_inc.clone());
                cx.notify();
            }),
        ))
        .child(stepper_btn(
            "qh-end-dec",
            "E-",
            fonts,
            theme,
            cx.listener(move |this, _, _, cx| {
                on_q5(this, end_dec.clone());
                cx.notify();
            }),
        ))
        .child(stepper_btn(
            "qh-end-inc",
            "E+",
            fonts,
            theme,
            cx.listener(move |this, _, _, cx| {
                on_q6(this, end_inc.clone());
                cx.notify();
            }),
        ))
        .child(
            div()
                .id("qh-motion-btn")
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(if q.reduced_motion {
                    theme.accent
                } else {
                    theme.bg_panel
                })
                .text_color(if q.reduced_motion {
                    theme.text_on_accent
                } else {
                    theme.text_primary
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_q2(this, toggle_motion.clone());
                    cx.notify();
                }))
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace).child(format!(
                        "Reduced Motion: {}",
                        if q.reduced_motion { "ON" } else { "OFF" }
                    )),
                ),
        )
        .child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .px_1p5()
                .py_0p5()
                .text_color(theme.text_primary)
                .child(format!("Toast: {}s", q.toast_timeout_secs.clamp(1, 60))),
        )
        .child(stepper_btn(
            "toast-timeout-dec",
            "-2s",
            fonts,
            theme,
            cx.listener(move |this, _, _, cx| {
                on_q7(this, toast_dec.clone());
                cx.notify();
            }),
        ))
        .child(stepper_btn(
            "toast-timeout-inc",
            "+2s",
            fonts,
            theme,
            cx.listener(move |this, _, _, cx| {
                on_q8(this, toast_inc.clone());
                cx.notify();
            }),
        ));

    let mut rules_list = div().flex().flex_col().gap_1p5();
    for rule in props.rules {
        let mut flipped_enabled = rule.clone();
        flipped_enabled.enabled = !flipped_enabled.enabled;
        let mut flipped_ctx = rule.clone();
        flipped_ctx.inject_into_context = !flipped_ctx.inject_into_context;
        let mut flipped_bypass = rule.clone();
        flipped_bypass.quiet_hours_bypass = !flipped_bypass.quiet_hours_bypass;
        let mut cd_dec = rule.clone();
        cd_dec.cooldown_secs = cd_dec.cooldown_secs.saturating_sub(60);
        let mut cd_inc = rule.clone();
        cd_inc.cooldown_secs = cd_inc.cooldown_secs.saturating_add(60).min(86_400);

        let on_r1 = callbacks.on_update_rule.clone();
        let on_r2 = callbacks.on_update_rule.clone();
        let on_r3 = callbacks.on_update_rule.clone();
        let on_r4 = callbacks.on_update_rule.clone();
        let on_r5 = callbacks.on_update_rule.clone();

        rules_list = rules_list.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_1p5()
                .rounded_sm()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_panel)
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .min_w_0()
                        .text_color(theme.text_primary)
                        .child(format!(
                            "{} (cd {}s, bypass:{})",
                            rule.kind_key, rule.cooldown_secs, rule.quiet_hours_bypass
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(stepper_btn(
                            SharedString::from(format!("rule-en-{}", rule.kind_key)),
                            if rule.enabled { "Enabled" } else { "Muted" },
                            fonts,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                on_r1(this, flipped_enabled.clone());
                                cx.notify();
                            }),
                        ))
                        .child(stepper_btn(
                            SharedString::from(format!("rule-ctx-{}", rule.kind_key)),
                            if rule.inject_into_context {
                                "Ctx:ON"
                            } else {
                                "Ctx:OFF"
                            },
                            fonts,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                on_r2(this, flipped_ctx.clone());
                                cx.notify();
                            }),
                        ))
                        .child(stepper_btn(
                            SharedString::from(format!("rule-byp-{}", rule.kind_key)),
                            if rule.quiet_hours_bypass {
                                "Bypass:ON"
                            } else {
                                "Bypass:OFF"
                            },
                            fonts,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                on_r3(this, flipped_bypass.clone());
                                cx.notify();
                            }),
                        ))
                        .child(stepper_btn(
                            SharedString::from(format!("rule-cd-dec-{}", rule.kind_key)),
                            "-60s",
                            fonts,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                on_r4(this, cd_dec.clone());
                                cx.notify();
                            }),
                        ))
                        .child(stepper_btn(
                            SharedString::from(format!("rule-cd-inc-{}", rule.kind_key)),
                            "+60s",
                            fonts,
                            theme,
                            cx.listener(move |this, _, _, cx| {
                                on_r5(this, cd_inc.clone());
                                cx.notify();
                            }),
                        )),
                ),
        );
    }

    let salience_preview = props
        .beacons
        .iter()
        .take(3)
        .map(|b| format!("{}={:.2}", b.kind.kind_key(), b.salience.value()))
        .collect::<Vec<_>>()
        .join(", ");

    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_3()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg_card)
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .min_w_0()
                .text_color(theme.text_primary)
                .child(format!(
                    "Beacon Rules & Salience{}",
                    if salience_preview.is_empty() {
                        String::new()
                    } else {
                        format!(" · Top: {salience_preview}")
                    }
                )),
        )
        .child(global_bar)
        .child(rules_list)
}

fn stepper_btn(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg_card)
        .text_color(theme.text_primary)
        .cursor_pointer()
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::Monospace).child(label))
}
