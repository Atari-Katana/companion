//! Routine catch-up processing, duplicate-free materialization, and prompt schedule formatting.
//!
//! 1. Responsibility: Runs idempotent downtime catch-up and produces `[UPCOMING SCHEDULE]` context text.
//! 2. Why it exists: Keeps `service.rs` cleanly decomposed below the 500-line ceiling.
//! 3. Architectural boundaries: Service helper methods implemented on `super::service::CalendarService`.
//! 4. Dependencies: `chrono`, `companion-core`, `crate::{error,recurrence,service}`.
//! 5. Relationships: Invoked by `CalendarProcessorSubscriber`, `turn_runner.rs`, and Phase 6 signals.

use chrono::{DateTime, TimeDelta, Utc};
use companion_core::{
    CalendarEvent, DomainEvent, EventId, EventStatus, RoutineRecord, RoutineTargetKind, TaskId,
    TaskRecord, TaskStatus,
};

use crate::error::CalendarError;
use crate::recurrence::expand_rrule_occurrences;
use crate::service::{CalendarService, CatchupSummary};

const CATCHUP_CURSOR_KEY: &str = "calendar_last_processed_at";

impl CalendarService {
    /// Runs catch-up from the stored `calendar_last_processed_at` cursor through `now`, persisting the new cursor.
    pub async fn run_catchup_tick(
        &self,
        now: DateTime<Utc>,
    ) -> Result<CatchupSummary, CalendarError> {
        let last_processed = self
            .chat_repo
            .get_app_state(CATCHUP_CURSOR_KEY)
            .await?
            .and_then(|raw| DateTime::parse_from_rfc3339(raw.trim_matches('"')).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|| {
                now.checked_sub_signed(TimeDelta::minutes(5))
                    .unwrap_or(DateTime::<Utc>::MIN_UTC)
            });

        let bounded_start = last_processed.min(now).max(
            now.checked_sub_signed(TimeDelta::days(30))
                .unwrap_or(DateTime::<Utc>::MIN_UTC),
        );
        let summary = self.process_window(bounded_start, now).await?;
        self.chat_repo
            .set_app_state(CATCHUP_CURSOR_KEY, &format!("\"{}\"", now.to_rfc3339()))
            .await?;
        Ok(summary)
    }

    /// Materializes due routine occurrences in `[window_start, now]` idempotently, fires due reminders, and flags overdue tasks.
    pub async fn process_window(
        &self,
        window_start: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<CatchupSummary, CalendarError> {
        let mut summary = CatchupSummary::default();
        let routines = self.repo.list_routines().await?;

        for r in routines.into_iter().filter(|r| r.active) {
            let occs = expand_rrule_occurrences(
                r.starts_at,
                &r.timezone,
                &r.rrule,
                window_start,
                now,
                512,
            )?;
            for occ in occs {
                if self.materialize_single(&r, occ, now).await? {
                    summary.materialized_count += 1;
                    self.event_bus.publish(DomainEvent::RoutineDue {
                        routine_id: r.id,
                        title: r.title.clone(),
                        scheduled_for: occ,
                    });
                }
            }
        }

        for rem in self.repo.list_due_reminders(now).await? {
            self.repo.mark_reminder_fired(&rem.id, now).await?;
            summary.reminders_fired += 1;
            self.event_bus.publish(DomainEvent::CalendarReminderDue {
                event_id: rem.event_id,
                task_id: rem.task_id,
                title: rem.title,
                remind_at: rem.remind_at,
            });
        }

        for t in self.repo.list_tasks().await? {
            if !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled)
                && let Some(due) = t.due_at
                && due < now
            {
                summary.overdue_tasks += 1;
                self.event_bus.publish(DomainEvent::TaskOverdueDetected {
                    task_id: t.id,
                    title: t.title,
                    due_at: due,
                });
            }
        }

        Ok(summary)
    }

    async fn materialize_single(
        &self,
        r: &RoutineRecord,
        occ: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<bool, CalendarError> {
        let occ_key = occ.to_rfc3339();
        let ev_id = matches!(
            r.target_kind,
            RoutineTargetKind::EventOnly | RoutineTargetKind::Both
        )
        .then(EventId::new);
        let task_id = matches!(
            r.target_kind,
            RoutineTargetKind::TaskOnly | RoutineTargetKind::Both
        )
        .then(TaskId::new);

        let dur = TimeDelta::try_minutes(r.duration_minutes.clamp(5, 10_080))
            .unwrap_or_else(|| TimeDelta::minutes(30));
        let ends_at = occ
            .checked_add_signed(dur)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);

        let ev = ev_id.map(|id| CalendarEvent {
            id,
            title: r.title.clone(),
            description: r.description.clone(),
            starts_at: occ,
            ends_at,
            timezone: r.timezone.clone(),
            rrule: None,
            status: EventStatus::Scheduled,
            linked_task_id: task_id,
            routine_id: Some(r.id),
            created_at: now,
            updated_at: now,
        });
        let task = task_id.map(|id| TaskRecord {
            id,
            title: r.title.clone(),
            description: r.description.clone(),
            priority: r.default_priority,
            due_at: Some(ends_at),
            status: TaskStatus::Todo,
            parent_task_id: None,
            dependencies: Vec::new(),
            linked_event_id: ev_id,
            routine_id: Some(r.id),
            completed_at: None,
            created_at: now,
            updated_at: now,
        });

        Ok(self
            .repo
            .materialize_routine_occurrence(r.id, &occ_key, ev.as_ref(), task.as_ref(), now)
            .await?)
    }

    /// Formats upcoming events & due/overdue tasks within `horizon_hours` for conversational injection.
    pub async fn format_upcoming_schedule(
        &self,
        now: DateTime<Utc>,
        horizon_hours: i64,
    ) -> Result<String, CalendarError> {
        let delta = TimeDelta::try_hours(horizon_hours.clamp(1, 8_760))
            .unwrap_or_else(|| TimeDelta::hours(24));
        let end = now
            .checked_add_signed(delta)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        let events = self.list_events_in_window(now, end).await?;
        let tasks = self.repo.list_tasks().await?;

        let mut lines = Vec::new();
        for ev in events
            .into_iter()
            .filter(|e| e.status == EventStatus::Scheduled)
            .take(5)
        {
            lines.push(format!(
                "- Event: '{}' at {} ({})",
                ev.title,
                ev.starts_at.format("%Y-%m-%d %H:%M UTC"),
                ev.timezone
            ));
        }
        for t in tasks
            .into_iter()
            .filter(|t| !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled))
            .take(5)
        {
            let due_str = t
                .due_at
                .map(|d| {
                    if d < now {
                        format!("OVERDUE since {}", d.format("%Y-%m-%d %H:%M UTC"))
                    } else {
                        format!("due {}", d.format("%Y-%m-%d %H:%M UTC"))
                    }
                })
                .unwrap_or_else(|| "no due date".to_owned());
            lines.push(format!(
                "- Task [{:?}]: '{}' ({due_str})",
                t.priority, t.title
            ));
        }

        if lines.is_empty() {
            Ok(String::new())
        } else {
            Ok(format!("[UPCOMING SCHEDULE]\n{}", lines.join("\n")))
        }
    }
}
