//! Left vertical Activity Rail (`58px`) for switching Inspector panes, Focus Mode, and Theme.
//!
//! 1. Responsibility: Renders primary studio navigation, active counts, Focus toggle, and Theme switcher.
//! 2. Why it exists: Keeps navigation calm, thumb-reachable, and completely off the chat header.
//! 3. Architectural boundaries: Stateless GPUI layout component invoking parent callbacks.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{layout,primitives,theme,typography}`.
//! 5. Relationships: Placed at the left edge of `ChatWorkspaceView::render`.

use companion_core::FontRole;
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px};

use crate::layout::InspectorPane;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Read-only view model driving [`render_activity_rail`].
pub struct ActivityRailProps<'a> {
    /// Currently open single-slot inspector pane, if any.
    pub active_inspector: Option<InspectorPane>,
    /// Whether Focus Mode / Quiet Hours suppression is manually enabled.
    pub focus_mode: bool,
    /// Count of persisted conversation threads for the active persona.
    pub thread_count: usize,
    /// Count of open active Attention Beacons in scope.
    pub active_beacon_count: usize,
    /// Whether an `Actionable+` beacon recently arrived and `reduced_motion` is off.
    pub beacon_pulse: bool,
    /// Count of upcoming tasks + events surfaced in the Plan badge.
    pub schedule_count: usize,
    /// Count of newly detected library files awaiting action.
    pub pending_library_count: usize,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Resolved color palette.
    pub theme: &'a ThemeColors,
}

/// Interactive callbacks triggered by Activity Rail tiles.
pub struct ActivityRailCallbacks<FPane, FFocus> {
    /// Toggle or switch the active [`InspectorPane`].
    pub on_toggle_pane: FPane,
    /// Toggle Focus Mode (`UiCommand::SetFocusMode`).
    pub on_toggle_focus: FFocus,
}

/// Renders the fixed `58px` vertical Studio Activity Rail.
pub fn render_activity_rail<V: 'static>(
    props: ActivityRailProps<'_>,
    cb: ActivityRailCallbacks<
        impl Fn(&mut V, InspectorPane) + Clone + 'static,
        impl Fn(&mut V) + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let theme = props.theme;
    let fonts = props.fonts;

    let brand_tile = div()
        .w(px(40.0))
        .h(px(36.0))
        .rounded_md()
        .bg(theme.accent)
        .text_color(theme.text_on_accent)
        .flex()
        .items_center()
        .justify_center()
        .child(
            apply_font_role(div(), fonts, FontRole::Headings)
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .child("CP"),
        );

    let mut nav_stack = div().flex().flex_col().items_center().gap_1p5();
    for pane in InspectorPane::ALL {
        let active = props.active_inspector == Some(pane);
        let badge = match pane {
            InspectorPane::Threads if props.thread_count > 0 => Some(props.thread_count),
            InspectorPane::Beacons if props.active_beacon_count > 0 => {
                Some(props.active_beacon_count)
            }
            InspectorPane::Schedule if props.schedule_count > 0 => Some(props.schedule_count),
            InspectorPane::Library if props.pending_library_count > 0 => {
                Some(props.pending_library_count)
            }
            _ => None,
        };
        let highlight_pulse = pane == InspectorPane::Beacons && props.beacon_pulse && !active;
        let on_pane = cb.on_toggle_pane.clone();
        nav_stack = nav_stack.child(render_rail_tile(
            pane,
            active,
            highlight_pulse,
            badge,
            theme,
            fonts,
            cx,
            move |this| on_pane(this, pane),
        ));
    }

    let on_focus = cb.on_toggle_focus;
    let focus_btn = div()
        .id("rail-focus-toggle")
        .w(px(44.0))
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(if props.focus_mode {
            theme.accent
        } else {
            theme.border
        })
        .bg(if props.focus_mode {
            theme.accent
        } else {
            theme.bg_card
        })
        .text_color(if props.focus_mode {
            theme.text_on_accent
        } else {
            theme.text_muted
        })
        .hover(move |s| {
            if props.focus_mode {
                s.bg(theme.accent_secondary)
                    .border_color(theme.accent_secondary)
            } else {
                s.bg(theme.bg_sheet)
                    .border_color(theme.accent)
                    .text_color(theme.text_primary)
            }
        })
        .cursor_pointer()
        .flex()
        .flex_col()
        .items_center()
        .on_click(cx.listener(move |this, _, _, cx| {
            on_focus(this);
            cx.notify();
        }))
        .child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .child("FC"),
        )
        .child(
            div()
                .text_xs()
                .child(if props.focus_mode { "Focus" } else { "Quiet" }),
        );

    div()
        .w(px(58.0))
        .flex_shrink_0()
        .h_full()
        .py_2()
        .px_1()
        .bg(theme.bg_rail)
        .border_r_1()
        .border_color(theme.border)
        .flex()
        .flex_col()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(brand_tile)
                .child(nav_stack),
        )
        .child(div().flex().flex_col().items_center().child(focus_btn))
}

#[allow(clippy::too_many_arguments)]
fn render_rail_tile<V: 'static>(
    pane: InspectorPane,
    active: bool,
    highlight_pulse: bool,
    badge: Option<usize>,
    theme: &ThemeColors,
    fonts: &FontManager,
    cx: &mut Context<V>,
    on_click: impl Fn(&mut V) + 'static,
) -> impl IntoElement {
    let border_col = if active {
        theme.accent
    } else if highlight_pulse {
        theme.warning
    } else {
        theme.border
    };
    let bg_col = if active {
        theme.bg_sheet
    } else {
        theme.bg_rail
    };
    let ink_col = if active {
        theme.accent
    } else {
        theme.text_muted
    };

    let code_text = if let Some(n) = badge {
        format!("{}·{n}", pane.code())
    } else {
        pane.code().to_owned()
    };

    div()
        .id(SharedString::from(format!("rail-pane-{}", pane.code())))
        .w(px(48.0))
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(border_col)
        .bg(bg_col)
        .text_color(ink_col)
        .hover(|s| {
            s.bg(theme.bg_sheet)
                .border_color(theme.accent_secondary)
                .text_color(theme.text_primary)
        })
        .cursor_pointer()
        .flex()
        .flex_col()
        .items_center()
        .on_click(cx.listener(move |this, _, _, cx| {
            on_click(this);
            cx.notify();
        }))
        .child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .child(code_text),
        )
        .child(div().text_xs().child(pane.short_label()))
}
