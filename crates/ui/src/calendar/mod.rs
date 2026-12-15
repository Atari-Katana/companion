//! GPUI Calendar, Week, Agenda, Task List, Routine & CRUD Editor subsystem.
//!
//! 1. Responsibility: Renders Day/Week/Agenda/Tasks/Routines views and interactive CRUD editors.
//! 2. Why it exists: Gives users interactive scheduling, task/routine controls, and sync feedback.
//! 3. Architectural boundaries: Stateless GPUI panel builder emitting `UiCommand`s.
//! 4. Dependencies: `gpui`, `chrono`, `companion-core`, `crate::{text_input,theme,typography}`.
//! 5. Relationships: Mounted in `crates/ui/src/layout/inspector.rs` when `InspectorPane::Schedule` is active.

pub mod editors;
pub mod views;

use companion_core::{
    CalendarEvent, EventId, EventStatus, FontRole, RoutineId, RoutineRecord, RoutineTargetKind,
    TaskId, TaskPriority, TaskRecord, TaskStatus,
};
use gpui::{Context, Div, KeyDownEvent, SharedString, Window, div, prelude::*};

use crate::text_input::UiTextInput;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Identifies which interactive draft field inside the Schedule panel is focused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarInputField {
    /// Event, task, or routine title input.
    Title,
    /// Relative offset (`+1h`) or RFC 3339 start/due timestamp input.
    When,
    /// RFC 5545 RRULE expression input.
    Rrule,
}

/// Active view mode inside the Calendar & Task drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CalendarTab {
    /// Events overlapping the user's current local calendar day.
    Day,
    /// 7-day rolling schedule overview.
    Week,
    /// Chronological agenda across events and unfinished tasks.
    #[default]
    Agenda,
    /// Task hierarchy with priorities, subtasks, dependencies, and sync toggles.
    Tasks,
    /// Recurring routine definitions and pause/delete controls.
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
    /// Draft title input.
    pub title_input: &'a UiTextInput,
    /// Draft timestamp/offset input.
    pub when_input: &'a UiTextInput,
    /// Draft RRULE input.
    pub rrule_input: &'a UiTextInput,
    /// Current window for input focus highlights.
    pub window: &'a Window,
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

/// Input focus and key-down callbacks for [`render_calendar_panel`].
pub struct CalendarInputCallbacks<FFocus, FKey> {
    /// Focus a calendar input field.
    pub on_focus_input: FFocus,
    /// Handle key-down inside a calendar input field.
    pub on_key_input: FKey,
}

/// Interactive callbacks emitted by [`render_calendar_panel`].
pub struct CalendarCallbacks<
    FTab,
    FToggleTask,
    FToggleEvent,
    FDelEvent,
    FDelTask,
    FTogRoutine,
    FDelRoutine,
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
    /// Pause or resume routine by ID.
    pub on_toggle_routine: FTogRoutine,
    /// Delete routine by ID.
    pub on_delete_routine: FDelRoutine,
    /// Cycle draft task priority.
    pub on_cycle_priority: FCyclePrio,
    /// Cycle draft IANA timezone.
    pub on_cycle_timezone: FCycleTz,
    /// Create event from inputs in draft timezone.
    pub on_create_event: FCreateEv,
    /// Create task from inputs with draft priority.
    pub on_create_task: FCreateTask,
    /// Create routine from inputs.
    pub on_create_routine: FCreateRoutine,
    /// Trigger immediate catch-up / refresh.
    pub on_refresh: FRefresh,
}

/// Renders the Calendar, Routines & Task Manager workspace panel cleanly within `390px`.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn render_calendar_panel<V: 'static>(
    props: CalendarPanelProps<'_>,
    cb: CalendarCallbacks<
        impl Fn(&mut V, CalendarTab) + Clone + 'static,
        impl Fn(&mut V, TaskId, TaskStatus) + Clone + 'static,
        impl Fn(&mut V, EventId, EventStatus) + Clone + 'static,
        impl Fn(&mut V, EventId) + Clone + 'static,
        impl Fn(&mut V, TaskId) + Clone + 'static,
        impl Fn(&mut V, RoutineId, bool) + Clone + 'static,
        impl Fn(&mut V, RoutineId) + Clone + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V, String) + 'static,
        impl Fn(&mut V, TaskPriority) + 'static,
        impl Fn(&mut V, String, RoutineTargetKind) + 'static,
        impl Fn(&mut V) + 'static,
    >,
    input_cb: CalendarInputCallbacks<
        impl Fn(&mut V, CalendarInputField, &mut Window) + Clone + 'static,
        impl Fn(&mut V, CalendarInputField, &KeyDownEvent, &mut Window, &mut Context<V>)
        + Clone
        + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let fonts = props.fonts;
    let theme = props.theme;
    let mut tab_row = div().flex().flex_wrap().items_center().gap_1();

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
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_tab(this, tab);
                    cx.notify();
                }))
                .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(tab.label())),
        );
    }

    let editor_bar = editors::render_quick_editors(
        props.draft_priority,
        props.draft_timezone,
        props.title_input,
        props.when_input,
        props.rrule_input,
        props.window,
        fonts,
        theme,
        cb.on_cycle_priority,
        cb.on_cycle_timezone,
        cb.on_create_event,
        cb.on_create_task,
        cb.on_create_routine,
        cb.on_refresh,
        input_cb.on_focus_input,
        input_cb.on_key_input,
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
        cb.on_toggle_routine,
        cb.on_delete_routine,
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
            apply_font_role(div(), fonts, FontRole::Headings)
                .min_w_0()
                .text_color(theme.text_primary)
                .child("Schedule, Routines & Tasks"),
        )
        .child(tab_row)
        .child(editor_bar)
        .child(body)
}
