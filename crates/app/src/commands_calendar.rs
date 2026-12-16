//! Calendar, task, and routine UI command handlers.
//!
//! 1. Responsibility: Dispatches event/task/routine CRUD, completion sync, and catch-up refresh commands.
//! 2. Why it exists: Keeps `crates/app/src/commands.rs` modular and well under 500 lines.
//! 3. Architectural boundaries: Background Tokio command handler; never touches GPUI threads.
//! 4. Dependencies: `chrono`, `companion-{calendar,core,ui}`, `tokio::sync`.
//! 5. Relationships: Delegated from `handle_ui_command` in `crates/app/src/commands.rs`.

use chrono::{DateTime, Utc};
use companion_calendar::{
    CalendarService, CreateEventParams, CreateRoutineParams, CreateTaskParams,
};
use companion_core::{SyncOrigin, TaskPriority};
use companion_ui::{UiCommand, UiEvent};
use tokio::sync::mpsc;

use crate::commands::CommandContext;

/// Emits full calendar events, tasks, and routines snapshot to GPUI.
pub(crate) async fn emit_calendar_state(
    calendar: &CalendarService,
    event_tx: &mpsc::Sender<UiEvent>,
) {
    let events = calendar.list_all_events().await.unwrap_or_default();
    let tasks = calendar.list_tasks().await.unwrap_or_default();
    let routines = calendar.list_routines().await.unwrap_or_default();
    let _ = event_tx
        .send(UiEvent::CalendarUpdated {
            events,
            tasks,
            routines,
        })
        .await;
}

/// Executes Phase 4 calendar/task/routine commands cleanly.
pub(crate) async fn handle_calendar_command(cmd: UiCommand, ctx: &CommandContext) {
    let res = match cmd {
        UiCommand::CreateEvent {
            title,
            starts_at_rfc3339,
            ends_at_rfc3339,
            timezone,
            rrule,
        } => match (parse_utc(&starts_at_rfc3339), parse_utc(&ends_at_rfc3339)) {
            (Ok(starts_at), Ok(ends_at)) => ctx
                .calendar
                .create_event(CreateEventParams {
                    title,
                    description: String::new(),
                    starts_at,
                    ends_at,
                    timezone,
                    rrule,
                    linked_task_id: None,
                })
                .await
                .map(|_| ()),
            (Err(e), _) | (_, Err(e)) => {
                emit_cal_err(&ctx.event_tx, e).await;
                return;
            }
        },
        UiCommand::SetEventStatus { event_id, status } => {
            ctx.calendar
                .set_event_status(event_id, status, SyncOrigin::Direct)
                .await
        }
        UiCommand::DeleteEvent { event_id } => ctx.calendar.delete_event(event_id).await,
        UiCommand::CreateTask {
            title,
            priority,
            due_at_rfc3339,
        } => {
            let due_at = match due_at_rfc3339.as_deref().map(parse_utc).transpose() {
                Ok(dt) => dt,
                Err(e) => {
                    emit_cal_err(&ctx.event_tx, e).await;
                    return;
                }
            };
            ctx.calendar
                .create_task(CreateTaskParams {
                    title,
                    description: String::new(),
                    priority,
                    due_at,
                    parent_task_id: None,
                    dependencies: Vec::new(),
                    linked_event_id: None,
                })
                .await
                .map(|_| ())
        }
        UiCommand::SetTaskStatus { task_id, status } => {
            ctx.calendar
                .set_task_status(task_id, status, SyncOrigin::Direct)
                .await
        }
        UiCommand::DeleteTask { task_id } => ctx.calendar.delete_task(task_id).await,
        UiCommand::CreateRoutine {
            title,
            timezone,
            rrule,
            target_kind,
        } => ctx
            .calendar
            .create_routine(CreateRoutineParams {
                title,
                description: String::new(),
                timezone,
                starts_at: Utc::now(),
                rrule,
                target_kind,
                default_priority: TaskPriority::Medium,
                duration_minutes: 30,
            })
            .await
            .map(|_| ()),
        UiCommand::DeleteRoutine { routine_id } => ctx.calendar.delete_routine(routine_id).await,
        UiCommand::ToggleRoutineActive { routine_id, active } => {
            ctx.calendar.set_routine_active(routine_id, active).await
        }
        UiCommand::RefreshCalendar => ctx.calendar.run_catchup_tick(Utc::now()).await.map(|_| ()),
        other => {
            crate::commands_beacons::handle_beacon_command(other, ctx).await;
            return;
        }
    };

    match res {
        Ok(()) => emit_calendar_state(&ctx.calendar, &ctx.event_tx).await,
        Err(err) => emit_cal_err(&ctx.event_tx, format!("calendar operation failed: {err}")).await,
    }
}

fn parse_utc(raw: &str) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| format!("invalid RFC 3339 timestamp '{raw}': {e}"))
}

async fn emit_cal_err(event_tx: &mpsc::Sender<UiEvent>, error: String) {
    let _ = event_tx
        .send(UiEvent::StreamError {
            conversation_id: None,
            message_id: None,
            turn_id: None,
            final_content: None,
            final_reasoning: None,
            error,
        })
        .await;
}
