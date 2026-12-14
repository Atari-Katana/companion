//! SQLite row decoders for Phase 4 calendar events, tasks, routines, and reminders.
//!
//! 1. Responsibility: Decodes `sqlx::sqlite::SqliteRow` values into typed calendar/task domain records.
//! 2. Why it exists: Keeps `repo_calendar.rs` compact and comfortably under the 500-line ceiling.
//! 3. Architectural boundaries: Internal helper module of `crates/storage`.
//! 4. Dependencies: `sqlx`, `chrono`, `dreadnought-core`, `crate::error::StorageError`.
//! 5. Relationships: Called by `crates/storage/src/repo_calendar.rs`.

use chrono::{DateTime, Utc};
use dreadnought_core::{
    CalendarEvent, EventId, EventStatus, ReminderRecord, RoutineId, RoutineRecord,
    RoutineTargetKind, TaskId, TaskPriority, TaskRecord, TaskStatus,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::error::StorageError;

pub(crate) fn decode_event_row(row: &SqliteRow) -> Result<CalendarEvent, StorageError> {
    let id = parse_id::<EventId>("calendar_events.id", &row.try_get::<String, _>("id")?)?;
    let linked_task_id = row
        .try_get::<Option<String>, _>("linked_task_id")?
        .map(|s| parse_id::<TaskId>("calendar_events.linked_task_id", &s))
        .transpose()?;
    let routine_id = row
        .try_get::<Option<String>, _>("routine_id")?
        .map(|s| parse_id::<RoutineId>("calendar_events.routine_id", &s))
        .transpose()?;
    Ok(CalendarEvent {
        id,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        starts_at: parse_dt(
            "calendar_events.starts_at",
            &row.try_get::<String, _>("starts_at")?,
        )?,
        ends_at: parse_dt(
            "calendar_events.ends_at",
            &row.try_get::<String, _>("ends_at")?,
        )?,
        timezone: row.try_get("timezone")?,
        rrule: row.try_get("rrule")?,
        status: EventStatus::from_db_str(&row.try_get::<String, _>("status")?),
        linked_task_id,
        routine_id,
        created_at: parse_dt(
            "calendar_events.created_at",
            &row.try_get::<String, _>("created_at")?,
        )?,
        updated_at: parse_dt(
            "calendar_events.updated_at",
            &row.try_get::<String, _>("updated_at")?,
        )?,
    })
}

pub(crate) fn decode_task_row(
    row: &SqliteRow,
    dependencies: Vec<TaskId>,
) -> Result<TaskRecord, StorageError> {
    let id = parse_id::<TaskId>("tasks.id", &row.try_get::<String, _>("id")?)?;
    let parent_task_id = row
        .try_get::<Option<String>, _>("parent_task_id")?
        .map(|s| parse_id::<TaskId>("tasks.parent_task_id", &s))
        .transpose()?;
    let linked_event_id = row
        .try_get::<Option<String>, _>("linked_event_id")?
        .map(|s| parse_id::<EventId>("tasks.linked_event_id", &s))
        .transpose()?;
    let routine_id = row
        .try_get::<Option<String>, _>("routine_id")?
        .map(|s| parse_id::<RoutineId>("tasks.routine_id", &s))
        .transpose()?;
    Ok(TaskRecord {
        id,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        priority: TaskPriority::from_db_str(&row.try_get::<String, _>("priority")?),
        due_at: row
            .try_get::<Option<String>, _>("due_at")?
            .map(|s| parse_dt("tasks.due_at", &s))
            .transpose()?,
        status: TaskStatus::from_db_str(&row.try_get::<String, _>("status")?),
        parent_task_id,
        dependencies,
        linked_event_id,
        routine_id,
        completed_at: row
            .try_get::<Option<String>, _>("completed_at")?
            .map(|s| parse_dt("tasks.completed_at", &s))
            .transpose()?,
        created_at: parse_dt("tasks.created_at", &row.try_get::<String, _>("created_at")?)?,
        updated_at: parse_dt("tasks.updated_at", &row.try_get::<String, _>("updated_at")?)?,
    })
}

pub(crate) fn decode_routine_row(row: &SqliteRow) -> Result<RoutineRecord, StorageError> {
    let id = parse_id::<RoutineId>("routines.id", &row.try_get::<String, _>("id")?)?;
    let active_int: i64 = row.try_get("active")?;
    Ok(RoutineRecord {
        id,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        timezone: row.try_get("timezone")?,
        starts_at: parse_dt(
            "routines.starts_at",
            &row.try_get::<String, _>("starts_at")?,
        )?,
        rrule: row.try_get("rrule")?,
        target_kind: RoutineTargetKind::from_db_str(&row.try_get::<String, _>("target_kind")?),
        default_priority: TaskPriority::from_db_str(&row.try_get::<String, _>("default_priority")?),
        duration_minutes: row.try_get("duration_minutes")?,
        active: active_int != 0,
        created_at: parse_dt(
            "routines.created_at",
            &row.try_get::<String, _>("created_at")?,
        )?,
        updated_at: parse_dt(
            "routines.updated_at",
            &row.try_get::<String, _>("updated_at")?,
        )?,
    })
}

pub(crate) fn decode_reminder_row(row: &SqliteRow) -> Result<ReminderRecord, StorageError> {
    Ok(ReminderRecord {
        id: row.try_get("id")?,
        event_id: row
            .try_get::<Option<String>, _>("event_id")?
            .map(|s| parse_id::<EventId>("reminders.event_id", &s))
            .transpose()?,
        task_id: row
            .try_get::<Option<String>, _>("task_id")?
            .map(|s| parse_id::<TaskId>("reminders.task_id", &s))
            .transpose()?,
        remind_at: parse_dt(
            "reminders.remind_at",
            &row.try_get::<String, _>("remind_at")?,
        )?,
        title: row.try_get("title")?,
        fired_at: row
            .try_get::<Option<String>, _>("fired_at")?
            .map(|s| parse_dt("reminders.fired_at", &s))
            .transpose()?,
    })
}

pub(crate) fn parse_id<T: std::str::FromStr>(
    field: &'static str,
    raw: &str,
) -> Result<T, StorageError>
where
    <T as std::str::FromStr>::Err: ToString,
{
    raw.parse::<T>().map_err(|e| StorageError::CorruptData {
        field,
        details: e.to_string(),
    })
}

pub(crate) fn parse_dt(field: &'static str, raw: &str) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field,
            details: e.to_string(),
        })
}
