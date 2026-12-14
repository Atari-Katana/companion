//! GPUI Calendar, Week, Agenda, Task List, Routine & CRUD Editor subsystem.
//!
//! 1. Responsibility: Renders Day/Week/Agenda/Tasks/Routines views and emits CRUD commands.
//! 2. Why it exists: Gives users interactive scheduling, subtask/dependency inspection, and sync controls.
//! 3. Architectural boundaries: Stateless GPUI panel builder emitting `UiCommand`s.
//! 4. Dependencies: `gpui`, `chrono`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Mounted in `crates/ui/src/layout/inspector.rs` when `InspectorPane::Schedule` is active.

pub mod editors;
pub mod views;

use companion_core::{
    CalendarEvent, EventId, EventStatus, FontRole, RoutineRecord, RoutineTargetKind, TaskId,
    TaskPriority, TaskRecord, TaskStatus,
};
use gpui::{Context, Div, SharedString, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Active view mode inside the Calendar & Task drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CalendarTab {
    /// Events scheduled for the current UTC day.
    Day,
    /// 7-day rolling schedule overview.
    Week,
    /// Chronological agenda across events and upcoming tasks.
    #[default]
    Agenda,
    /// Task hierarchy with priorities, subtasks, dependencies, and sync toggles.
    Tasks,
    /// Recurring routine definitions and materialization targets.
    Routines,
}

impl CalendarTab {
    /// Human-readable tab caption.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Week => "Week",
            Self::Agenda => "Agenda",
            Self::Tasks => "Tasks",
            Self::Routines => "Routines",
        }
    }
}

/// Read-only view model for [`render_calendar_panel`].
pub struct CalendarPanelProps<'a> {
    /// Currently selected tab.
    pub active_tab: CalendarTab,
    /// Draft priority cycled in quick task editor.
    pub draft_priority: TaskPriority,
    /// Draft timezone cycled in event/routine editors.
    pub draft_timezone: &'a str,
    /// Persisted calendar events.
    pub events: &'a [CalendarEvent],
    /// Persisted tasks.
    pub tasks: &'a [TaskRecord],
    /// Persisted recurring routines.
    pub routines: &'a [RoutineRecord],
    /// Typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Interactive callbacks emitted by [`render_calendar_panel`].
pub struct CalendarCallbacks<
    FTab,
    FToggleTask,
    FToggleEvent,
    FDelEvent,
    FDelTask,
    FCyclePrio,
    FCycleTz,
    FCreateEv,
    FCreateTask,
    FCreateRoutine,
    FRefresh,
> {
    /// Switch active calendar tab.
    pub on_select_tab: FTab,
    /// Complete or reopen a task (triggers bidirectional event sync).
    pub on_toggle_task: FToggleTask,
    /// Complete or reopen an event (triggers bidirectional task sync).
    pub on_toggle_event: FToggleEvent,
    /// Delete event by ID.
    pub on_delete_event: FDelEvent,
    /// Delete task by ID.
    pub on_delete_task: FDelTask,
    /// Cycle draft task priority.
    pub on_cycle_priority: FCyclePrio,
    /// Cycle draft IANA timezone.
    pub on_cycle_timezone: FCycleTz,
    /// Create quick event at +1h in draft timezone.
    pub on_create_event: FCreateEv,
    /// Create quick task with draft priority.
    pub on_create_task: FCreateTask,
    /// Create daily routine template.
    pub on_create_routine: FCreateRoutine,
    /// Trigger immediate catch-up / refresh.
    pub on_refresh: FRefresh,
}

/// Renders the Calendar, Routines & Task Manager workspace panel.
pub fn render_calendar_panel<V: 'static>(
    props: CalendarPanelProps<'_>,
    cb: CalendarCallbacks<
        impl Fn(&mut V, CalendarTab) + Clone + 'static,
        impl Fn(&mut V, TaskId, TaskStatus) + Clone + 'static,
        impl Fn(&mut V, EventId, EventStatus) + Clone + 'static,
        impl Fn(&mut V, EventId) + Clone + 'static,
        impl Fn(&mut V, TaskId) + Clone + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V, String) + 'static,
        impl Fn(&mut V, TaskPriority) + 'static,
        impl Fn(&mut V, String, RoutineTargetKind) + 'static,
        impl Fn(&mut V) + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let fonts = props.fonts;
    let theme = props.theme;
    let mut tab_row = div().flex().items_center().gap_1();

    for tab in [
        CalendarTab::Day,
        CalendarTab::Week,
        CalendarTab::Agenda,
        CalendarTab::Tasks,
        CalendarTab::Routines,
    ] {
        let on_tab = cb.on_select_tab.clone();
        let active = props.active_tab == tab;
        tab_row = tab_row.child(
            div()
                .id(SharedString::from(format!("cal-tab-{}", tab.label())))
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .bg(if active { theme.accent } else { theme.bg_card })
                .text_color(if active {
                    theme.text_on_accent
                } else {
                    theme.text_primary
                })
                .on_click(cx.listener(move |this, _, _, _| on_tab(this, tab)))
                .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(tab.label())),
        );
    }

    let editor_bar = editors::render_quick_editors(
        props.draft_priority,
        props.draft_timezone,
        fonts,
        theme,
        cb.on_cycle_priority,
        cb.on_cycle_timezone,
        cb.on_create_event,
        cb.on_create_task,
        cb.on_create_routine,
        cb.on_refresh,
        cx,
    );

    let body = views::render_tab_body(
        props.active_tab,
        props.events,
        props.tasks,
        props.routines,
        fonts,
        theme,
        cb.on_toggle_task,
        cb.on_toggle_event,
        cb.on_delete_event,
        cb.on_delete_task,
        cx,
    );

    div()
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
                .items_center()
                .justify_between()
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .text_color(theme.text_primary)
                        .child("Schedule, Routines & Tasks"),
                )
                .child(tab_row),
        )
        .child(editor_bar)
        .child(body)
}
