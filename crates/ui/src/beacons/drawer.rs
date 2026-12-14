//! Keyboard-navigable Attention Beacon Drawer (`Ctrl+Shift+B`) with Inspect/Ask/Snooze/Resolve actions.
//!
//! 1. Responsibility: Renders filter tabs, salience-ranked Beacon cards, and quick lifecycle actions.
//! 2. Why it exists: Enables rapid triage of background alerts cleanly without losing chat context.
//! 3. Architectural boundaries: Stateless GPUI view component emitting actions via callbacks.
//! 4. Dependencies: `chrono`, `gpui`, `dreadnought-core`, `crate::{beacons,theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/chat/panels.rs`.

use chrono::{Duration, Local, NaiveTime, TimeZone, Utc};
use dreadnought_core::{Beacon, BeaconId, BeaconSeverity, BeaconState, FontRole, SourceRef};
use gpui::{Context, Div, SharedString, div, prelude::*};

use crate::beacons::severity_color;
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
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Callbacks wired from the Beacon Drawer to `UiCommand` dispatchers.
pub struct BeaconDrawerCallbacks<FTab, FInspect, FAsk, FAck, FSnooze, FRes, FDiss, FFocus, FSet> {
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

/// Renders the Attention Beacon Drawer panel.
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
                theme.bg_code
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
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .text_color(theme.text_primary)
                        .child("Attention Beacons (Ctrl+Shift+B)"),
                )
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
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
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
                            theme.bg_code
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
                            theme.bg_code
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

    let mut list = div()
        .id("beacon-cards-scroll")
        .flex()
        .flex_col()
        .gap_2()
        .max_h(gpui::px(240.0))
        .overflow_y_scroll();

    if filtered.is_empty() {
        list = list.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_color(theme.text_muted)
                .child("No beacons in this filter."),
        );
    } else {
        for b in filtered {
            let sev_col = severity_color(b.severity, theme);
            let bid = b.id;
            let sref = b.source_ref.clone();
            let ask_beacon = b.clone();
            let on_inspect = callbacks.on_inspect.clone();
            let on_ask = callbacks.on_ask_persona.clone();
            let on_ack = callbacks.on_acknowledge.clone();
            let on_snooze1 = callbacks.on_snooze_until.clone();
            let on_snooze2 = callbacks.on_snooze_until.clone();
            let on_snooze3 = callbacks.on_snooze_until.clone();
            let on_snooze4 = callbacks.on_snooze_until.clone();
            let on_res = callbacks.on_resolve.clone();
            let on_dis = callbacks.on_dismiss.clone();

            let mut actions = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(card_btn(
                    "inspect",
                    bid,
                    "Inspect",
                    theme,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_inspect(this, sref.clone());
                        cx.notify();
                    }),
                ))
                .child(card_btn(
                    "ask",
                    bid,
                    "Ask Persona",
                    theme,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_ask(this, &ask_beacon);
                        cx.notify();
                    }),
                ));

            if b.state == BeaconState::Active {
                actions = actions
                    .child(card_btn(
                        "ack",
                        bid,
                        "Ack",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_ack(this, bid);
                            cx.notify();
                        }),
                    ))
                    .child(card_btn(
                        "snz15",
                        bid,
                        "15m",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_snooze1(this, bid, Utc::now() + Duration::minutes(15));
                            cx.notify();
                        }),
                    ))
                    .child(card_btn(
                        "snz1h",
                        bid,
                        "1h",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_snooze2(this, bid, Utc::now() + Duration::hours(1));
                            cx.notify();
                        }),
                    ))
                    .child(card_btn(
                        "snz4h",
                        bid,
                        "4h",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_snooze3(this, bid, Utc::now() + Duration::hours(4));
                            cx.notify();
                        }),
                    ))
                    .child(card_btn(
                        "snz9am",
                        bid,
                        "9AM",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_snooze4(this, bid, tomorrow_9am_utc());
                            cx.notify();
                        }),
                    ));
            }
            if b.state.is_open() {
                actions = actions
                    .child(card_btn(
                        "resolve",
                        bid,
                        "Resolve",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_res(this, bid);
                            cx.notify();
                        }),
                    ))
                    .child(card_btn(
                        "dismiss",
                        bid,
                        "Dismiss",
                        theme,
                        fonts,
                        cx.listener(move |this, _, _, cx| {
                            on_dis(this, bid);
                            cx.notify();
                        }),
                    ));
            }

            list = list.child(
                div()
                    .id(SharedString::from(format!("beacon-card-{bid}")))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(sev_col)
                    .bg(theme.bg_card)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                apply_font_role(div(), fonts, FontRole::GeneralUi)
                                    .text_color(theme.text_primary)
                                    .child(format!("[{}] {}", b.severity.label(), b.title)),
                            )
                            .child(
                                apply_font_role(div(), fonts, FontRole::Monospace)
                                    .text_color(sev_col)
                                    .child(format!(
                                        "{} · salience {:.2}",
                                        b.state.state_kind(),
                                        b.salience.value()
                                    )),
                            ),
                    )
                    .child(
                        apply_font_role(div(), fonts, FontRole::ChatBody)
                            .text_color(theme.text_muted)
                            .child(b.summary.clone()),
                    )
                    .child(actions),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_4()
        .py_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(header)
        .child(list)
}

fn card_btn(
    tag: &str,
    id: BeaconId,
    label: &'static str,
    theme: &ThemeColors,
    fonts: &FontManager,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(format!("b-{tag}-{id}")))
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg_canvas)
        .text_color(theme.text_primary)
        .cursor_pointer()
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::Monospace).child(label))
}
