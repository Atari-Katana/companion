//! Transactional bidirectional Event <-> Task completion sync with loop-prevention guard.
//!
//! 1. Responsibility: Atomically propagates completion/reopen status between linked events and tasks.
//! 2. Why it exists: Guarantees event and task completions never diverge or trigger infinite loops.
//! 3. Architectural boundaries: Service sync coordinator backed by `CalendarRepository`.
//! 4. Dependencies: `chrono`, `companion-{core,storage}`, `crate::error::CalendarError`.
//! 5. Relationships: Called by `CalendarService` when UI or Rig tools update event/task status.

use chrono::Utc;
use companion_core::{EventId, EventStatus, SyncOrigin, TaskId, TaskStatus};
use companion_storage::CalendarRepository;

use crate::error::CalendarError;

/// Updates a task's status and, when `origin == SyncOrigin::Direct`, atomically syncs any linked event.
pub(crate) async fn update_task_status(
    repo: &CalendarRepository,
    task_id: TaskId,
    new_status: TaskStatus,
    origin: SyncOrigin,
) -> Result<(), CalendarError> {
    let task = repo
        .get_task(task_id)
        .await?
        .ok_or_else(|| CalendarError::NotFound(format!("task {task_id}")))?;

    let linked_event = match (origin, task.linked_event_id) {
        (SyncOrigin::Direct, Some(ev_id)) => {
            let mapped = task_to_event_status(new_status);
            // Skip redundant update if linked event already holds the target status (loop prevention).
            match repo.get_event(ev_id).await? {
                Some(ev) if ev.status != mapped => Some((ev_id, mapped)),
                _ => None,
            }
        }
        _ => None,
    };

    repo.update_task_status_tx(task_id, new_status, linked_event, Utc::now())
        .await?;
    Ok(())
}

/// Updates an event's status and, when `origin == SyncOrigin::Direct`, atomically syncs any linked task.
pub(crate) async fn update_event_status(
    repo: &CalendarRepository,
    event_id: EventId,
    new_status: EventStatus,
    origin: SyncOrigin,
) -> Result<(), CalendarError> {
    let ev = repo
        .get_event(event_id)
        .await?
        .ok_or_else(|| CalendarError::NotFound(format!("event {event_id}")))?;

    let linked_task = match (origin, ev.linked_task_id) {
        (SyncOrigin::Direct, Some(t_id)) => {
            let mapped = event_to_task_status(new_status);
            match repo.get_task(t_id).await? {
                Some(t) if task_to_event_status(t.status) != new_status => Some((t_id, mapped)),
                _ => None,
            }
        }
        _ => None,
    };

    repo.update_event_status_tx(event_id, new_status, linked_task, Utc::now())
        .await?;
    Ok(())
}

const fn task_to_event_status(status: TaskStatus) -> EventStatus {
    match status {
        TaskStatus::Done => EventStatus::Completed,
        TaskStatus::Cancelled => EventStatus::Cancelled,
        TaskStatus::Todo | TaskStatus::InProgress | TaskStatus::Blocked => EventStatus::Scheduled,
    }
}

const fn event_to_task_status(status: EventStatus) -> TaskStatus {
    match status {
        EventStatus::Completed => TaskStatus::Done,
        EventStatus::Cancelled => TaskStatus::Cancelled,
        EventStatus::Scheduled => TaskStatus::Todo,
    }
}
