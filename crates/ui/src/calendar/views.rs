//! Day, Week, Agenda, Task List, and Routines view renderers.
//!
//! 1. Responsibility: Renders schedule timelines and task hierarchies for each `CalendarTab`.
//! 2. Why it exists: Keeps calendar sub-views modular and comfortably under the 500-line ceiling.
//! 3. Architectural boundaries: Pure stateless GPUI sub-builder used by `calendar/mod.rs`.
//! 4. Dependencies: `gpui`, `chrono`, `chrono-tz`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Called inside `render_calendar_panel`.

use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use companion_core::{
    CalendarEvent, EventId, EventStatus, FontRole, RoutineId, RoutineRecord, TaskId, TaskPriority,
    TaskRecord, TaskStatus,
};
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*};

use super::CalendarTab;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Computes the DST-safe half-open UTC range `[day_start_utc, day_end_utc)` for local date `today`.
#[must_use]
pub fn local_day_utc_bounds(today: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    let start_naive = today.and_hms_opt(0, 0, 0).expect("valid midnight");
    let next_naive = (today + Duration::days(1))
        .and_hms_opt(0, 0, 0)
        .expect("valid next midnight");
    let start_utc = Local
        .from_local_datetime(&start_naive)
        .earliest()
        .map_or_else(
            || Utc.from_utc_datetime(&start_naive),
            |d| d.with_timezone(&Utc),
        );
    let end_utc = Local
        .from_local_datetime(&next_naive)
        .earliest()
        .map_or_else(
            || start_utc + Duration::hours(24),
            |d| d.with_timezone(&Utc),
        );
    (start_utc, end_utc)
}

/// Formats `dt` converted into IANA timezone `tz_name` (falling back to local timezone).
#[must_use]
pub fn format_event_time_in_tz(dt: DateTime<Utc>, tz_name: &str) -> String {
    if let Ok(tz) = tz_name.parse::<chrono_tz::Tz>() {
        return dt
            .with_timezone(&tz)
            .format("%Y-%m-%d %H:%M %Z")
            .to_string();
    }
    dt.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M Local")
        .to_string()
}

/// Renders the list view matching `active_tab` without nested scroll traps.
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
    on_toggle_routine: impl Fn(&mut V, RoutineId, bool) + Clone + 'static,
    on_delete_routine: impl Fn(&mut V, RoutineId) + Clone + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let mut list = div().id("calendar-tab-body").flex().flex_col().gap_1p5();
    let now = Utc::now();

    match active_tab {
        CalendarTab::Day => {
            let (day_start, day_end) = local_day_utc_bounds(Local::now().date_naive());
            let day_events: Vec<&CalendarEvent> = events
                .iter()
                .filter(|e| {
                    e.starts_at < day_end
                        && (e.ends_at > day_start
                            || (e.ends_at == e.starts_at && e.starts_at >= day_start))
                })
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
                .filter(|e| e.ends_at >= now - Duration::hours(12) && e.starts_at <= end)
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
            let upcoming_tasks: Vec<&TaskRecord> = tasks
                .iter()
                .filter(|t| !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled))
                .collect();
            if all_events.is_empty() && upcoming_tasks.is_empty() {
                list = list.child(empty_label("No upcoming events or tasks.", fonts, theme));
            } else {
                if !all_events.is_empty() {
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
                if !upcoming_tasks.is_empty() {
                    list = list.child(
                        apply_font_role(div(), fonts, FontRole::Monospace)
                            .text_xs()
                            .text_color(theme.text_muted)
                            .child(format!("Upcoming Tasks ({})", upcoming_tasks.len())),
                    );
                    for t in upcoming_tasks {
                        list = list.child(render_task_row(
                            t,
                            fonts,
                            theme,
                            on_toggle_task.clone(),
                            on_delete_task.clone(),
                            cx,
                        ));
                    }
                }
            }
        }
        CalendarTab::Tasks => {
            if tasks.is_empty() {
                list = list.child(empty_label("No tasks created yet.", fonts, theme));
            }
            for t in tasks {
                list = list.child(render_task_row(
                    t,
                    fonts,
                    theme,
                    on_toggle_task.clone(),
                    on_delete_task.clone(),
                    cx,
                ));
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
                let rid = r.id;
                let next_active = !r.active;
                let on_tog = on_toggle_routine.clone();
                let on_del = on_delete_routine.clone();
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .min_w_0()
                                .text_color(if r.active {
                                    theme.text_primary
                                } else {
                                    theme.text_muted
                                })
                                .child(format!(
                                    "{} ({}) · {}",
                                    r.title,
                                    r.timezone,
                                    if r.active { "Active" } else { "Paused" }
                                )),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .min_w_0()
                                .text_color(theme.text_muted)
                                .child(format!("{} · {:?}", r.rrule, r.target_kind)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(small_btn(
                                    SharedString::from(format!("routine-toggle-{rid}")),
                                    if r.active { "Pause" } else { "Resume" },
                                    theme.accent,
                                    theme.text_on_accent,
                                    fonts,
                                    cx.listener(move |this, _, _, cx| {
                                        on_tog(this, rid, next_active);
                                        cx.notify();
                                    }),
                                ))
                                .child(small_btn(
                                    SharedString::from(format!("routine-del-{rid}")),
                                    "Del",
                                    theme.bg_panel,
                                    theme.danger,
                                    fonts,
                                    cx.listener(move |this, _, _, cx| {
                                        on_del(this, rid);
                                        cx.notify();
                                    }),
                                )),
                        ),
                );
            }
        }
    }
    list
}

fn render_task_row<V: 'static>(
    t: &TaskRecord,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_toggle_task: impl Fn(&mut V, TaskId, TaskStatus) + Clone + 'static,
    on_delete_task: impl Fn(&mut V, TaskId) + Clone + 'static,
    cx: &mut Context<V>,
) -> Div {
    let tid = t.id;
    let done = t.status == TaskStatus::Done;
    let next_status = if done {
        TaskStatus::Todo
    } else {
        TaskStatus::Done
    };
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
    let due_str = t
        .due_at
        .map(|d| format!(" · due {}", d.with_timezone(&Local).format("%m-%d %H:%M")))
        .unwrap_or_default();

    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_1p5()
        .p_2()
        .rounded_sm()
        .bg(theme.bg_card)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .flex_shrink_0()
                        .text_color(prio_color)
                        .child(format!("[{:?}]", t.priority)),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .min_w_0()
                        .text_color(if done {
                            theme.text_muted
                        } else {
                            theme.text_primary
                        })
                        .child(format!(
                            "{prefix}{}{dep_badge}{link_badge}{due_str}",
                            t.title
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .child(small_btn(
                    SharedString::from(format!("task-toggle-{tid}")),
                    if done { "Reopen" } else { "Done" },
                    theme.accent,
                    theme.text_on_accent,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_toggle_task(this, tid, next_status);
                        cx.notify();
                    }),
                ))
                .child(small_btn(
                    SharedString::from(format!("task-del-{tid}")),
                    "Del",
                    theme.bg_panel,
                    theme.danger,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_delete_task(this, tid);
                        cx.notify();
                    }),
                )),
        )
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
        let time_str = format_event_time_in_tz(ev.starts_at, &ev.timezone);
        list = list.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_1p5()
                .p_2()
                .rounded_sm()
                .bg(theme.bg_card)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .min_w_0()
                                .text_color(if done {
                                    theme.text_muted
                                } else {
                                    theme.text_primary
                                })
                                .child(format!("{}{link}", ev.title)),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .min_w_0()
                                .text_color(theme.text_muted)
                                .child(format!("{time_str} ({}) · {:?}", ev.timezone, ev.status)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .child(small_btn(
                            SharedString::from(format!("ev-toggle-{eid}")),
                            if done { "Reopen" } else { "Complete" },
                            theme.accent,
                            theme.text_on_accent,
                            fonts,
                            cx.listener(move |this, _, _, cx| {
                                on_tog(this, eid, next);
                                cx.notify();
                            }),
                        ))
                        .child(small_btn(
                            SharedString::from(format!("ev-del-{eid}")),
                            "Del",
                            theme.bg_panel,
                            theme.danger,
                            fonts,
                            cx.listener(move |this, _, _, cx| {
                                on_del(this, eid);
                                cx.notify();
                            }),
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
