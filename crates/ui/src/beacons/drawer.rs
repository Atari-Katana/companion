//! Keyboard-navigable Attention Beacon Drawer (`Ctrl+Shift+B`) with Inspect/Ask/Snooze/Resolve actions.
//!
//! 1. Responsibility: Renders filter tabs, salience-ranked Beacon cards, and quick lifecycle actions.
//! 2. Why it exists: Enables rapid triage of background alerts cleanly without losing chat context.
//! 3. Architectural boundaries: Stateless GPUI view component emitting actions via callbacks.
//! 4. Dependencies: `chrono`, `gpui`, `companion-core`, `crate::{beacons,theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/layout/inspector.rs`.

use chrono::{Duration, Local, NaiveTime, TimeZone, Utc};
use companion_core::{Beacon, BeaconId, BeaconSeverity, BeaconState, FontRole, SourceRef};
use gpui::{Context, Div, div, prelude::*};

use super::cards::render_beacon_card;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Filter tabs exposed in the Attention Beacon Drawer header (§4.14F).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeaconFilterTab {
    /// All open (`Active` + `Acknowledged`) beacons.
    All,
    /// Open beacons with `severity >= Actionable`.
    ActionablePlus,
    /// Currently `Snoozed` beacons.
    Snoozed,
    /// Terminal (`Resolved`, `Dismissed`, `Expired`) beacon history.
    History,
}

/// View properties driving [`render_beacon_drawer`].
pub struct BeaconDrawerProps<'a> {
    /// Currently selected filter tab.
    pub tab: BeaconFilterTab,
    /// Scoped beacons visible to the active persona (already sorted by salience DESC).
    pub beacons: &'a [Beacon],
    /// Whether the inline Beacon Rules & Salience Settings sub-view is open.
    pub show_settings: bool,
    /// Active Focus Mode flag.
    pub focus_mode: bool,
    /// Whether an assistant response is currently streaming (guards `Ask Persona`).
    pub is_streaming: bool,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Callbacks wired from the Beacon Drawer to `UiCommand` dispatchers.
pub struct BeaconDrawerCallbacks<
    FTab,
    FInspect,
    FAsk,
    FAck,
    FSnooze,
    FRes,
    FDiss,
    FFocus,
    FSet,
    FRefresh,
> {
    /// Switch active filter tab.
    pub on_select_tab: FTab,
    /// Navigate directly to the beacon's `SourceRef`.
    pub on_inspect: FInspect,
    /// Pre-fill or send contextual prompt referencing the beacon to the active persona.
    pub on_ask_persona: FAsk,
    /// Acknowledge active beacon.
    pub on_acknowledge: FAck,
    /// Snooze active beacon until `DateTime<Utc>`.
    pub on_snooze_until: FSnooze,
    /// Resolve open beacon.
    pub on_resolve: FRes,
    /// Dismiss open beacon.
    pub on_dismiss: FDiss,
    /// Toggle manual Focus Mode.
    pub on_toggle_focus: FFocus,
    /// Toggle Rules & Salience Settings view.
    pub on_toggle_settings: FSet,
    /// Refresh Attention Beacons (`UiCommand::RefreshBeacons`).
    pub on_refresh: FRefresh,
}

/// Computes `Tomorrow 09:00 AM` local time converted to UTC for quick snooze.
#[must_use]
pub fn tomorrow_9am_utc() -> chrono::DateTime<Utc> {
    let today = Local::now().date_naive();
    let target_date = today + Duration::days(1);
    let nine_am = NaiveTime::from_hms_opt(9, 0, 0).expect("valid 09:00");
    let naive_dt = target_date.and_time(nine_am);
    Local.from_local_datetime(&naive_dt).single().map_or_else(
        || Utc::now() + Duration::hours(12),
        |dt| dt.with_timezone(&Utc),
    )
}

/// Renders the Attention Beacon Drawer panel cleanly inside `390px`.
#[allow(clippy::too_many_arguments)]
pub fn render_beacon_drawer<V: 'static>(
    props: BeaconDrawerProps<'_>,
    callbacks: BeaconDrawerCallbacks<
        impl Fn(&mut V, BeaconFilterTab) + Clone + 'static,
        impl Fn(&mut V, SourceRef) + Clone + 'static,
        impl Fn(&mut V, &Beacon) + Clone + 'static,
        impl Fn(&mut V, BeaconId) + Clone + 'static,
        impl Fn(&mut V, BeaconId, chrono::DateTime<Utc>) + Clone + 'static,
        impl Fn(&mut V, BeaconId) + Clone + 'static,
        impl Fn(&mut V, BeaconId) + Clone + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V) + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let theme = props.theme;
    let fonts = props.fonts;

    let filtered: Vec<&Beacon> = props
        .beacons
        .iter()
        .filter(|b| match props.tab {
            BeaconFilterTab::All => {
                matches!(
                    b.state,
                    BeaconState::Active | BeaconState::Acknowledged { .. }
                )
            }
            BeaconFilterTab::ActionablePlus => {
                b.severity >= BeaconSeverity::Actionable
                    && matches!(
                        b.state,
                        BeaconState::Active | BeaconState::Acknowledged { .. }
                    )
            }
            BeaconFilterTab::Snoozed => matches!(b.state, BeaconState::Snoozed { .. }),
            BeaconFilterTab::History => b.state.is_terminal(),
        })
        .collect();

    let tab_btn = |id: &'static str, label: &'static str, tab: BeaconFilterTab| {
        let on_tab = callbacks.on_select_tab.clone();
        let active = props.tab == tab;
        div()
            .id(id)
            .px_2()
            .py_0p5()
            .rounded_sm()
            .bg(if active { theme.accent } else { theme.bg_card })
            .text_color(if active {
                theme.text_on_accent
            } else {
                theme.text_primary
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                on_tab(this, tab);
                cx.notify();
            }))
            .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(label))
    };

    let on_focus = callbacks.on_toggle_focus;
    let on_settings = callbacks.on_toggle_settings;
    let on_refresh = callbacks.on_refresh;

    let top_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_1p5()
        .child(
            apply_font_role(div(), fonts, FontRole::Headings)
                .min_w_0()
                .text_color(theme.text_primary)
                .child("Attention Beacons"),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .id("beacon-refresh-btn")
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(theme.border)
                        .text_color(theme.text_primary)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_refresh(this);
                            cx.notify();
                        }))
                        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child("Refresh")),
                )
                .child(
                    div()
                        .id("beacon-focus-toggle")
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(if props.focus_mode {
                            theme.warning
                        } else {
                            theme.bg_card
                        })
                        .text_color(if props.focus_mode {
                            theme.text_on_accent
                        } else {
                            theme.text_primary
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_focus(this);
                            cx.notify();
                        }))
                        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(
                            if props.focus_mode {
                                "Focus: ON"
                            } else {
                                "Focus: OFF"
                            },
                        )),
                )
                .child(
                    div()
                        .id("beacon-settings-toggle")
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(if props.show_settings {
                            theme.accent
                        } else {
                            theme.bg_card
                        })
                        .text_color(if props.show_settings {
                            theme.text_on_accent
                        } else {
                            theme.text_primary
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_settings(this);
                            cx.notify();
                        }))
                        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child("Rules")),
                ),
        );

    let tabs_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(tab_btn("beacon-tab-all", "All", BeaconFilterTab::All))
        .child(tab_btn(
            "beacon-tab-act",
            "Actionable+",
            BeaconFilterTab::ActionablePlus,
        ))
        .child(tab_btn(
            "beacon-tab-snoozed",
            "Snoozed",
            BeaconFilterTab::Snoozed,
        ))
        .child(tab_btn(
            "beacon-tab-hist",
            "History",
            BeaconFilterTab::History,
        ));

    let mut list = div().id("beacon-cards-scroll").flex().flex_col().gap_2();
    if filtered.is_empty() {
        list = list.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_color(theme.text_muted)
                .child("No beacons in this filter."),
        );
    } else {
        for b in filtered {
            list = list.child(render_beacon_card(
                b,
                props.is_streaming,
                fonts,
                theme,
                callbacks.on_inspect.clone(),
                callbacks.on_ask_persona.clone(),
                callbacks.on_acknowledge.clone(),
                callbacks.on_snooze_until.clone(),
                callbacks.on_resolve.clone(),
                callbacks.on_dismiss.clone(),
                cx,
            ));
        }
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(top_row)
        .child(tabs_row)
        .child(list)
}
