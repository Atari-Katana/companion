//! Day, Week, Agenda, Task List, and Routines view renderers.
//!
//! 1. Responsibility: Renders schedule timelines and task hierarchies for each `CalendarTab`.
//! 2. Why it exists: Keeps calendar sub-views modular and comfortably under the 500-line ceiling.
//! 3. Architectural boundaries: Pure stateless GPUI sub-builder used by `calendar/mod.rs`.
//! 4. Dependencies: `gpui`, `chrono`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Called inside `render_calendar_panel`.

use chrono::{Duration, Utc};
use companion_core::{
    CalendarEvent, EventId, EventStatus, FontRole, RoutineRecord, TaskId, TaskPriority, TaskRecord,
    TaskStatus,
};
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*};

use super::CalendarTab;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Renders the scrollable list view matching `active_tab`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_tab_body<V: 'static>(
    active_tab: CalendarTab,
    events: &[CalendarEvent],
    tasks: &[TaskRecord],
    routines: &[RoutineRecord],
    fonts: &FontManager,
    theme: &ThemeColors,
    on_toggle_task: impl Fn(&mut V, TaskId, TaskStatus) + Clone + 'static,
    on_toggle_event: impl Fn(&mut V, EventId, EventStatus) + Clone + 'static,
    on_delete_event: impl Fn(&mut V, EventId) + Clone + 'static,
    on_delete_task: impl Fn(&mut V, TaskId) + Clone + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let mut list = div()
        .id("calendar-tab-body")
        .flex()
        .flex_col()
        .gap_1()
        .max_h_48()
        .overflow_y_scroll();

    let now = Utc::now();
    match active_tab {
        CalendarTab::Day => {
            let today = now.date_naive();
            let day_events: Vec<&CalendarEvent> = events
                .iter()
                .filter(|e| e.starts_at.date_naive() == today)
                .collect();
            list = render_event_rows(
                &day_events,
                list,
                fonts,
                theme,
                on_toggle_event,
                on_delete_event,
                cx,
            );
        }
        CalendarTab::Week => {
            let end = now + Duration::days(7);
            let week_events: Vec<&CalendarEvent> = events
                .iter()
                .filter(|e| e.starts_at >= now - Duration::hours(12) && e.starts_at <= end)
                .collect();
            list = render_event_rows(
                &week_events,
                list,
                fonts,
                theme,
                on_toggle_event,
                on_delete_event,
                cx,
            );
        }
        CalendarTab::Agenda => {
            let all_events: Vec<&CalendarEvent> = events.iter().collect();
            list = render_event_rows(
                &all_events,
                list,
                fonts,
                theme,
                on_toggle_event,
                on_delete_event,
                cx,
            );
        }
        CalendarTab::Tasks => {
            if tasks.is_empty() {
                list = list.child(empty_label("No tasks created yet.", fonts, theme));
            }
            for t in tasks {
                let tid = t.id;
                let done = t.status == TaskStatus::Done;
                let next_status = if done {
                    TaskStatus::Todo
                } else {
                    TaskStatus::Done
                };
                let on_tog = on_toggle_task.clone();
                let on_del = on_delete_task.clone();
                let prio_color = match t.priority {
                    TaskPriority::Critical => theme.danger,
                    TaskPriority::High => theme.warning,
                    TaskPriority::Medium => theme.accent,
                    TaskPriority::Low => theme.text_muted,
                };
                let prefix = if t.parent_task_id.is_some() {
                    "  ↳ "
                } else {
                    ""
                };
                let dep_badge = if t.dependencies.is_empty() {
                    String::new()
                } else {
                    format!(" · {} dep(s)", t.dependencies.len())
                };
                let link_badge = if t.linked_event_id.is_some() {
                    " · Linked"
                } else {
                    ""
                };

                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    apply_font_role(div(), fonts, FontRole::Monospace)
                                        .text_color(prio_color)
                                        .child(format!("[{:?}]", t.priority)),
                                )
                                .child(
                                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                                        .text_color(if done {
                                            theme.text_muted
                                        } else {
                                            theme.text_primary
                                        })
                                        .child(format!(
                                            "{prefix}{}{dep_badge}{link_badge}",
                                            t.title
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(small_btn(
                                    SharedString::from(format!("task-toggle-{tid}")),
                                    if done { "Reopen" } else { "Done" },
                                    theme.accent,
                                    theme.text_on_accent,
                                    fonts,
                                    cx.listener(move |this, _, _, _| {
                                        on_tog(this, tid, next_status)
                                    }),
                                ))
                                .child(small_btn(
                                    SharedString::from(format!("task-del-{tid}")),
                                    "Del",
                                    theme.bg_panel,
                                    theme.danger,
                                    fonts,
                                    cx.listener(move |this, _, _, _| on_del(this, tid)),
                                )),
                        ),
                );
            }
        }
        CalendarTab::Routines => {
            if routines.is_empty() {
                list = list.child(empty_label(
                    "No recurring routines configured.",
                    fonts,
                    theme,
                ));
            }
            for r in routines {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .p_2()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .text_color(theme.text_primary)
                                .child(format!("{} ({})", r.title, r.timezone)),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .text_color(theme.text_muted)
                                .child(format!("{} · {:?}", r.rrule, r.target_kind)),
                        ),
                );
            }
        }
    }
    list
}

fn render_event_rows<V: 'static>(
    events: &[&CalendarEvent],
    mut list: Stateful<Div>,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_toggle_event: impl Fn(&mut V, EventId, EventStatus) + Clone + 'static,
    on_delete_event: impl Fn(&mut V, EventId) + Clone + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    if events.is_empty() {
        return list.child(empty_label("No events in this time window.", fonts, theme));
    }
    for ev in events {
        let eid = ev.id;
        let done = ev.status == EventStatus::Completed;
        let next = if done {
            EventStatus::Scheduled
        } else {
            EventStatus::Completed
        };
        let on_tog = on_toggle_event.clone();
        let on_del = on_delete_event.clone();
        let link = if ev.linked_task_id.is_some() {
            " · Synced"
        } else {
            ""
        };
        list = list.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p_2()
                .rounded_sm()
                .bg(theme.bg_card)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .text_color(if done {
                                    theme.text_muted
                                } else {
                                    theme.text_primary
                                })
                                .child(format!("{}{link}", ev.title)),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "{} ({}) · {:?}",
                                    ev.starts_at.format("%Y-%m-%d %H:%M UTC"),
                                    ev.timezone,
                                    ev.status
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(small_btn(
                            SharedString::from(format!("ev-toggle-{eid}")),
                            if done { "Reopen" } else { "Complete" },
                            theme.accent,
                            theme.text_on_accent,
                            fonts,
                            cx.listener(move |this, _, _, _| on_tog(this, eid, next)),
                        ))
                        .child(small_btn(
                            SharedString::from(format!("ev-del-{eid}")),
                            "Del",
                            theme.bg_panel,
                            theme.danger,
                            fonts,
                            cx.listener(move |this, _, _, _| on_del(this, eid)),
                        )),
                ),
        );
    }
    list
}

fn empty_label(text: &str, fonts: &FontManager, theme: &ThemeColors) -> Div {
    apply_font_role(div(), fonts, FontRole::Monospace)
        .text_color(theme.text_muted)
        .child(text.to_owned())
}

fn small_btn(
    id: SharedString,
    label: &str,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    fonts: &FontManager,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded_sm()
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(label.to_owned()))
}
