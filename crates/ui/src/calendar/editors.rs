//! Interactive quick-create controls and timezone/priority selectors for Calendar, Tasks, and Routines.
//!
//! 1. Responsibility: Renders CRUD creation controls emitting typed `UiCommand` payloads.
//! 2. Why it exists: Keeps calendar editor widgets cleanly separated from timeline views.
//! 3. Architectural boundaries: Pure stateless GPUI action bar helper.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/calendar/mod.rs`.

use companion_core::{FontRole, RoutineTargetKind, TaskPriority};
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Renders quick-create actions for Events, Tasks, and Recurring Routines.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_quick_editors<V: 'static>(
    draft_priority: TaskPriority,
    draft_timezone: &str,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_cycle_priority: impl Fn(&mut V) + 'static,
    on_cycle_timezone: impl Fn(&mut V) + 'static,
    on_create_event: impl Fn(&mut V, String) + 'static,
    on_create_task: impl Fn(&mut V, TaskPriority) + 'static,
    on_create_routine: impl Fn(&mut V, String, RoutineTargetKind) + 'static,
    on_refresh: impl Fn(&mut V) + 'static,
    cx: &mut Context<V>,
) -> Div {
    let tz_ev = draft_timezone.to_owned();
    let tz_rt = draft_timezone.to_owned();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(editor_btn(
            "cal-cycle-tz-btn",
            &format!("TZ: {draft_timezone}"),
            theme.bg_card,
            theme.text_primary,
            fonts,
            cx.listener(move |this, _, _, _| on_cycle_timezone(this)),
        ))
        .child(editor_btn(
            "cal-cycle-prio-btn",
            &format!("Priority: {draft_priority:?}"),
            theme.bg_card,
            theme.text_primary,
            fonts,
            cx.listener(move |this, _, _, _| on_cycle_priority(this)),
        ))
        .child(editor_btn(
            "cal-new-ev-btn",
            "+ Quick Event (+1h)",
            theme.accent,
            theme.text_on_accent,
            fonts,
            cx.listener(move |this, _, _, _| on_create_event(this, tz_ev.clone())),
        ))
        .child(editor_btn(
            "cal-new-task-btn",
            "+ New Task",
            theme.accent,
            theme.text_on_accent,
            fonts,
            cx.listener(move |this, _, _, _| on_create_task(this, draft_priority)),
        ))
        .child(editor_btn(
            "cal-new-routine-btn",
            "+ Daily Routine",
            theme.bg_card,
            theme.text_primary,
            fonts,
            cx.listener(move |this, _, _, _| {
                on_create_routine(this, tz_rt.clone(), RoutineTargetKind::Both);
            }),
        ))
        .child(editor_btn(
            "cal-refresh-btn",
            "Sync / Catch-Up",
            theme.bg_card,
            theme.text_muted,
            fonts,
            cx.listener(move |this, _, _, _| on_refresh(this)),
        ))
}

fn editor_btn(
    id: &'static str,
    label: &str,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    fonts: &FontManager,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(fg)
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(label.to_owned()))
}
