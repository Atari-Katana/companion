//! Salience-ranked Attention Beacon card rendering helper.
//!
//! 1. Responsibility: Renders a single Beacon card with severity badge, summary, and lifecycle buttons.
//! 2. Why it exists: Keeps `beacons/drawer.rs` modular and well under the 500-line ceiling.
//! 3. Architectural boundaries: Private submodule of `crate::beacons`.
//! 4. Dependencies: `chrono`, `gpui`, `companion-core`, `crate::{beacons,theme,typography}`.
//! 5. Relationships: Called by `crates/ui/src/beacons/drawer.rs`.

use chrono::{Duration, Utc};
use companion_core::{Beacon, BeaconId, BeaconState, FontRole, SourceRef};
use gpui::{Context, Div, SharedString, div, prelude::*};

use super::drawer::tomorrow_9am_utc;
use crate::beacons::severity_color;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_beacon_card<V: 'static>(
    b: &Beacon,
    is_streaming: bool,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_inspect: impl Fn(&mut V, SourceRef) + Clone + 'static,
    on_ask: impl Fn(&mut V, &Beacon) + Clone + 'static,
    on_ack: impl Fn(&mut V, BeaconId) + Clone + 'static,
    on_snooze: impl Fn(&mut V, BeaconId, chrono::DateTime<Utc>) + Clone + 'static,
    on_resolve: impl Fn(&mut V, BeaconId) + Clone + 'static,
    on_dismiss: impl Fn(&mut V, BeaconId) + Clone + 'static,
    cx: &mut Context<V>,
) -> gpui::Stateful<Div> {
    let sev_col = severity_color(b.severity, theme);
    let bid = b.id;
    let sref = b.source_ref.clone();
    let ask_beacon = b.clone();
    let mut actions = div().flex().flex_wrap().items_center().gap_1();

    if b.source_ref != SourceRef::None {
        actions = actions.child(card_btn(
            "inspect",
            bid,
            "Inspect",
            theme,
            fonts,
            cx.listener(move |this, _, _, cx| {
                on_inspect(this, sref.clone());
                cx.notify();
            }),
        ));
    }

    let ask_label = if is_streaming {
        "Draft Ask"
    } else {
        "Ask Persona"
    };
    actions = actions.child(card_btn(
        "ask",
        bid,
        ask_label,
        theme,
        fonts,
        cx.listener(move |this, _, _, cx| {
            on_ask(this, &ask_beacon);
            cx.notify();
        }),
    ));

    if b.state == BeaconState::Active {
        let s1 = on_snooze.clone();
        let s2 = on_snooze.clone();
        let s3 = on_snooze.clone();
        let s4 = on_snooze;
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
                    s1(this, bid, Utc::now() + Duration::minutes(15));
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
                    s2(this, bid, Utc::now() + Duration::hours(1));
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
                    s3(this, bid, Utc::now() + Duration::hours(4));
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
                    s4(this, bid, tomorrow_9am_utc());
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
                    on_resolve(this, bid);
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
                    on_dismiss(this, bid);
                    cx.notify();
                }),
            ));
    }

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
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .min_w_0()
                        .text_color(theme.text_primary)
                        .child(format!("[{}] {}", b.severity.label(), b.title)),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_xs()
                        .text_color(sev_col)
                        .child(format!(
                            "{} · {:.2}",
                            b.state.state_kind(),
                            b.salience.value()
                        )),
                ),
        )
        .child(
            apply_font_role(div(), fonts, FontRole::ChatBody)
                .min_w_0()
                .text_color(theme.text_muted)
                .child(b.summary.clone()),
        )
        .child(actions)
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
