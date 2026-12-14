//! Workspace sidebar, top header chrome, and dismissible error banners.
//!
//! 1. Responsibility: Renders conversation list sidebar, health/GPU header, and error banners.
//! 2. Why it exists: Keeps `ChatWorkspaceView` concise and well under the 500-line file limit.
//! 3. Architectural boundaries: Stateless GPUI chrome builders.
//! 4. Dependencies: `gpui`, `dreadnought-{core,progress}`, `crate::{bridge,theme,typography}`.
//! 5. Relationships: Invoked by `ChatWorkspaceView::render` in `crates/ui/src/chat/view.rs`.

use dreadnought_core::{
    Beacon, BeaconState, ConversationId, ConversationRecord, EngineHealthState, FontRole,
    OperationId,
};
use dreadnought_progress::OperationFailure;
use gpui::{Context, Div, GpuSpecs, SharedString, div, prelude::*};

use crate::beacons::{BeaconRailProps, render_beacon_rail};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Read-only view model for the conversation sidebar.
pub struct SidebarProps<'a> {
    /// Active persona display name.
    pub persona_name: &'a str,
    /// Conversations owned by the persona.
    pub conversations: &'a [ConversationRecord],
    /// Currently selected conversation ID.
    pub active_conversation: Option<ConversationId>,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Theme palette.
    pub theme: &'a ThemeColors,
}

/// Renders the left conversation sidebar with `+ New` button.
pub fn render_sidebar<V: 'static>(
    props: SidebarProps<'_>,
    cx: &mut Context<V>,
    on_new_chat: impl Fn(&mut V) + 'static,
    on_select_chat: impl Fn(&mut V, ConversationId) + Clone + 'static,
) -> Div {
    let fonts = props.fonts;
    let theme = props.theme;
    div()
        .w_64()
        .h_full()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(
            div()
                .p_3()
                .border_b_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .text_color(theme.text_primary)
                        .child(props.persona_name.to_owned()),
                )
                .child(
                    div()
                        .id("new-chat-btn")
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(theme.accent)
                        .cursor_pointer()
                        .text_color(theme.bg_code)
                        .on_click(cx.listener(move |this, _, _, _| on_new_chat(this)))
                        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child("+ New")),
                ),
        )
        .child(
            div()
                .id("conv-list")
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .overflow_y_scroll()
                .children(props.conversations.iter().map(|conv| {
                    let cid = conv.id;
                    let selected = props.active_conversation == Some(cid);
                    let on_select = on_select_chat.clone();
                    div()
                        .id(SharedString::from(format!("conv-{cid}")))
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(if selected {
                            theme.bg_card
                        } else {
                            theme.bg_panel
                        })
                        .hover(|s| s.bg(theme.bg_card))
                        .on_click(cx.listener(move |this, _, _, _| on_select(this, cid)))
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .text_color(theme.text_primary)
                                .child(conv.title.clone()),
                        )
                })),
        )
}

/// Read-only view model for the top workspace header bar.
pub struct HeaderProps<'a> {
    /// Dreadnought engine health state.
    pub engine_state: &'a EngineHealthState,
    /// Active model identifier if discovered.
    pub engine_model: Option<&'a str>,
    /// Latest health probe latency in milliseconds.
    pub engine_latency_ms: Option<u64>,
    /// Optional active GPUI hardware specs.
    pub gpu_specs: Option<&'a GpuSpecs>,
    /// Fallback OS/display label.
    pub platform_label: &'a str,
    /// Active persona emotion summary pill.
    pub emotion_badge: Option<&'a str>,
    /// Whether Chain of Verification is currently toggled ON.
    pub verify_enabled: bool,
    /// Whether Rig agent tool calling is currently toggled ON.
    pub tools_enabled: bool,
    /// Whether the Library panel is open.
    pub show_library: bool,
    /// Number of newly stabilized library files awaiting decision.
    pub new_library_count: usize,
    /// Whether the Calendar & Tasks drawer is open.
    pub show_calendar: bool,
    /// Whether the Personas & Emotion Inspector panel is expanded.
    pub show_personas: bool,
    /// Active persona-visible Attention Beacons shown in the Beacon Rail.
    pub beacons: &'a [Beacon],
    /// Whether the Attention Beacon Drawer is open.
    pub show_beacons: bool,
    /// Focus Mode / Quiet Hours suppression active state.
    pub focus_mode: bool,
    /// User preference disabling pulse animations on the Beacon Rail.
    pub reduced_motion: bool,
    /// Highlight pulse active for newly arrived `Actionable+` beacons.
    pub beacon_pulse: bool,
    /// Whether the Diagnostics panel is expanded.
    pub show_diagnostics: bool,
    /// Typography manager.
    pub fonts: &'a FontManager,
    /// Theme colors.
    pub theme: &'a ThemeColors,
}

/// Click handlers attached to the top workspace header bar toggles.
pub struct HeaderCallbacks<FVerify, FTools, FLibrary, FCal, FPersonas, FBeacons, FDiag> {
    /// Toggle Chain of Verification per-turn setting.
    pub on_toggle_verify: FVerify,
    /// Toggle Rig agent tool execution per-turn setting.
    pub on_toggle_tools: FTools,
    /// Toggle Library drawer panel.
    pub on_toggle_library: FLibrary,
    /// Toggle Calendar & Tasks drawer panel.
    pub on_toggle_calendar: FCal,
    /// Toggle Personas & Emotion Inspector panel.
    pub on_toggle_personas: FPersonas,
    /// Toggle Attention Beacon Drawer (`Ctrl+Shift+B`).
    pub on_toggle_beacons: FBeacons,
    /// Toggle Heartbeat & Hardware Diagnostics panel.
    pub on_toggle_diagnostics: FDiag,
}

/// Renders the top status bar with Dreadnought health, emotion pill, GPU specs, and panel toggles.
pub fn render_header<V: 'static>(
    props: HeaderProps<'_>,
    cx: &mut Context<V>,
    callbacks: HeaderCallbacks<
        impl Fn(&mut V, &mut Context<V>) + 'static,
        impl Fn(&mut V, &mut Context<V>) + 'static,
        impl Fn(&mut V, &mut Context<V>) + 'static,
        impl Fn(&mut V, &mut Context<V>) + 'static,
        impl Fn(&mut V, &mut Context<V>) + 'static,
        impl Fn(&mut V, &mut Context<V>) + 'static,
        impl Fn(&mut V, &mut Context<V>) + 'static,
    >,
) -> Div {
    let fonts = props.fonts;
    let theme = props.theme;
    let (health_label, health_color) = match props.engine_state {
        EngineHealthState::Healthy => ("Connected", theme.success),
        EngineHealthState::Unavailable => ("Unavailable", theme.warning),
        EngineHealthState::Unreachable => ("Unreachable", theme.danger),
        EngineHealthState::Unknown => ("Checking...", theme.text_muted),
    };
    let model_label = props.engine_model.unwrap_or("Model auto");
    let latency_label = props
        .engine_latency_ms
        .map(|ms| format!(" ({ms}ms)"))
        .unwrap_or_default();
    let gpu_label = props
        .gpu_specs
        .map(|g| format!("{} [{}]", g.device_name, g.driver_name))
        .unwrap_or_else(|| props.platform_label.to_owned());

    div()
        .flex()
        .items_center()
        .justify_between()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().size_2p5().rounded_full().bg(health_color))
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .text_color(theme.text_primary)
                        .child(format!("{health_label}{latency_label} · {model_label}")),
                )
                .children(props.emotion_badge.map(|badge| {
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .text_color(theme.text_muted)
                        .child(badge.to_owned())
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(theme.text_muted)
                        .child(gpu_label),
                )
                .child(header_toggle_btn(
                    "verify-toggle-btn",
                    if props.verify_enabled {
                        "Verify: ON"
                    } else {
                        "Verify: OFF"
                    },
                    props.verify_enabled,
                    fonts,
                    theme,
                    cx.listener(move |this, _, _, cx| (callbacks.on_toggle_verify)(this, cx)),
                ))
                .child(header_toggle_btn(
                    "tools-toggle-btn",
                    if props.tools_enabled {
                        "Tools: ON"
                    } else {
                        "Tools: OFF"
                    },
                    props.tools_enabled,
                    fonts,
                    theme,
                    cx.listener(move |this, _, _, cx| (callbacks.on_toggle_tools)(this, cx)),
                ))
                .child(header_toggle_btn(
                    "library-toggle-btn",
                    &if props.new_library_count > 0 {
                        format!("Library ({})", props.new_library_count)
                    } else {
                        "Library".to_owned()
                    },
                    props.show_library,
                    fonts,
                    theme,
                    cx.listener(move |this, _, _, cx| (callbacks.on_toggle_library)(this, cx)),
                ))
                .child(header_toggle_btn(
                    "calendar-toggle-btn",
                    "Schedule",
                    props.show_calendar,
                    fonts,
                    theme,
                    cx.listener(move |this, _, _, cx| (callbacks.on_toggle_calendar)(this, cx)),
                ))
                .child(header_toggle_btn(
                    "personas-toggle-btn",
                    "Personas",
                    props.show_personas,
                    fonts,
                    theme,
                    cx.listener(move |this, _, _, cx| (callbacks.on_toggle_personas)(this, cx)),
                ))
                .child({
                    let active_count = props
                        .beacons
                        .iter()
                        .filter(|b| b.state == BeaconState::Active)
                        .count();
                    let highest_severity = props
                        .beacons
                        .iter()
                        .filter(|b| b.state == BeaconState::Active)
                        .map(|b| b.severity)
                        .max();
                    render_beacon_rail(
                        BeaconRailProps {
                            active_count,
                            highest_severity,
                            focus_mode: props.focus_mode,
                            pulse_active: props.beacon_pulse,
                            reduced_motion: props.reduced_motion,
                            drawer_open: props.show_beacons,
                            fonts,
                            theme,
                        },
                        cx,
                        callbacks.on_toggle_beacons,
                    )
                })
                .child(header_toggle_btn(
                    "diag-toggle-btn",
                    "Diagnostics",
                    props.show_diagnostics,
                    fonts,
                    theme,
                    cx.listener(move |this, _, _, cx| (callbacks.on_toggle_diagnostics)(this, cx)),
                )),
        )
}

fn header_toggle_btn(
    id: &'static str,
    label: &str,
    active: bool,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .bg(if active { theme.accent } else { theme.bg_card })
        .cursor_pointer()
        .text_color(if active {
            theme.bg_code
        } else {
            theme.text_primary
        })
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(label.to_owned()))
}

/// Renders a dismissible error banner in the main workspace column.
pub fn render_error_banner<V: 'static>(
    id: &str,
    message: String,
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_dismiss: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Div {
    div()
        .px_4()
        .py_2()
        .bg(theme.danger.opacity(0.2))
        .border_b_1()
        .border_color(theme.danger)
        .flex()
        .items_center()
        .justify_between()
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .text_color(theme.text_primary)
                .child(message),
        )
        .child(
            div()
                .id(SharedString::from(id.to_owned()))
                .px_2()
                .py_0p5()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| on_dismiss(this, cx)))
                .child("Dismiss"),
        )
}

/// Helper rendering all operation failure banners from `ProgressSnapshot`.
pub fn render_operation_error_banners<V: 'static>(
    errors: &[OperationFailure],
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_dismiss: impl Fn(&mut V, OperationId) + Clone + 'static,
) -> Vec<Div> {
    errors
        .iter()
        .map(|op_err| {
            let op_id = op_err.id;
            let dismiss_fn = on_dismiss.clone();
            render_error_banner(
                &format!("dismiss-op-{op_id}"),
                format!("{} failed: {}", op_err.label, op_err.error),
                fonts,
                theme,
                cx,
                move |this, _| dismiss_fn(this, op_id),
            )
        })
        .collect()
}
