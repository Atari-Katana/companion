//! High-level Calendar, Task, Routine, Reminder, Catch-up, and Context Formatting service.
//!
//! 1. Responsibility: Manages scheduling CRUD, DAG validation, catch-up materialization, sync, and context formatting.
//! 2. Why it exists: Centralizes schedule invariants and bridges storage to heartbeat, context, agents, and signals.
//! 3. Architectural boundaries: Service layer over `CalendarRepository`, `ChatRepository`, and `EventBus`.
//! 4. Dependencies: `chrono`, `companion-{core,storage}`, `uuid`.
//! 5. Relationships: Owned by `AppRuntime` and queried by `crates/{context,agents,signals,ui}`.

use std::collections::{HashSet, VecDeque};

use chrono::{DateTime, Utc};
use companion_core::{
    CalendarEvent, EventBus, EventId, EventStatus, ReminderRecord, RoutineId, RoutineRecord,
    RoutineTargetKind, SyncOrigin, TaskId, TaskPriority, TaskRecord, TaskStatus,
};
use companion_storage::{CalendarRepository, ChatRepository};

use crate::error::CalendarError;
use crate::recurrence::{expand_rrule_occurrences, parse_timezone, validate_rrule};
use crate::sync;

/// Report summarizing one catch-up or heartbeat schedule evaluation pass.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CatchupSummary {
    /// Number of newly materialized routine occurrences (duplicate occurrences excluded).
    pub materialized_count: usize,
    /// Number of reminders newly fired during this window.
    pub reminders_fired: usize,
    /// Number of overdue unfinished tasks currently active.
    pub overdue_tasks: usize,
}

/// Parameters for creating a new calendar event.
#[derive(Debug, Clone)]
pub struct CreateEventParams {
    /// Event title.
    pub title: String,
    /// Optional description.
    pub description: String,
    /// UTC start timestamp.
    pub starts_at: DateTime<Utc>,
    /// UTC end timestamp.
    pub ends_at: DateTime<Utc>,
    /// IANA timezone (e.g. `"UTC"`, `"America/New_York"`).
    pub timezone: String,
    /// Optional RFC 5545 RRULE string.
    pub rrule: Option<String>,
    /// Optional pre-linked task ID.
    pub linked_task_id: Option<TaskId>,
}

/// Parameters for creating a new task.
#[derive(Debug, Clone)]
pub struct CreateTaskParams {
    /// Task title.
    pub title: String,
    /// Optional details.
    pub description: String,
    /// Priority tier.
    pub priority: TaskPriority,
    /// Optional UTC due date.
    pub due_at: Option<DateTime<Utc>>,
    /// Optional parent task ID for subtask trees.
    pub parent_task_id: Option<TaskId>,
    /// Initial prerequisite dependency task IDs.
    pub dependencies: Vec<TaskId>,
    /// Optional pre-linked calendar event ID.
    pub linked_event_id: Option<EventId>,
}

/// Parameters for creating a recurring routine.
#[derive(Debug, Clone)]
pub struct CreateRoutineParams {
    /// Routine title.
    pub title: String,
    /// Routine description.
    pub description: String,
    /// IANA timezone string.
    pub timezone: String,
    /// Initial anchor timestamp in UTC.
    pub starts_at: DateTime<Utc>,
    /// RFC 5545 RRULE expression.
    pub rrule: String,
    /// Materialization target kind (`EventOnly | TaskOnly | Both`).
    pub target_kind: RoutineTargetKind,
    /// Default priority when creating tasks.
    pub default_priority: TaskPriority,
    /// Duration in minutes for generated calendar events.
    pub duration_minutes: i64,
}

/// Unified Calendar, Routine, Reminder & Task service.
#[derive(Clone)]
pub struct CalendarService {
    pub(crate) repo: CalendarRepository,
    pub(crate) chat_repo: ChatRepository,
    pub(crate) event_bus: EventBus,
}

impl CalendarService {
    /// Creates a new [`CalendarService`] backed by SQLite repositories and `EventBus`.
    #[must_use]
    pub fn new(db: &companion_storage::Database, event_bus: EventBus) -> Self {
        Self {
            repo: CalendarRepository::new(db.clone()),
            chat_repo: ChatRepository::new(db.clone()),
            event_bus,
        }
    }

    /// Creates and validates a calendar event.
    pub async fn create_event(
        &self,
        params: CreateEventParams,
    ) -> Result<CalendarEvent, CalendarError> {
        let _ = parse_timezone(&params.timezone)?;
        if params.ends_at < params.starts_at {
            return Err(CalendarError::InvalidRange(
                "event ends_at must be >= starts_at".to_owned(),
            ));
        }
        if let Some(ref rr) = params.rrule {
            validate_rrule(rr, &params.timezone, params.starts_at)?;
        }
        let now = Utc::now();
        let ev = CalendarEvent {
            id: EventId::new(),
            title: params.title,
            description: params.description,
            starts_at: params.starts_at,
            ends_at: params.ends_at,
            timezone: params.timezone,
            rrule: params.rrule,
            status: EventStatus::Scheduled,
            linked_task_id: params.linked_task_id,
            routine_id: None,
            created_at: now,
            updated_at: now,
        };
        self.repo.upsert_event(&ev).await?;
        Ok(ev)
    }

    /// Lists events whose start or expanded recurrence falls within `[window_start, window_end]`.
    pub async fn list_events_in_window(
        &self,
        window_start: DateTime<Utc>,
        window_end: DateTime<Utc>,
    ) -> Result<Vec<CalendarEvent>, CalendarError> {
        let base_events = self.repo.list_events().await?;
        expand_events_in_window(base_events, window_start, window_end)
    }

    /// Lists all raw persisted calendar events.
    pub async fn list_all_events(&self) -> Result<Vec<CalendarEvent>, CalendarError> {
        Ok(self.repo.list_events().await?)
    }

    /// Deletes a calendar event by ID.
    pub async fn delete_event(&self, id: EventId) -> Result<(), CalendarError> {
        self.repo.delete_event(id).await?;
        Ok(())
    }

    /// Creates a task after checking any initial dependencies for cycles.
    pub async fn create_task(&self, params: CreateTaskParams) -> Result<TaskRecord, CalendarError> {
        let now = Utc::now();
        let id = TaskId::new();
        for &dep in &params.dependencies {
            if dep == id || self.repo.get_task(dep).await?.is_none() {
                return Err(CalendarError::NotFound(format!("dependency task {dep}")));
            }
        }
        let task = TaskRecord {
            id,
            title: params.title,
            description: params.description,
            priority: params.priority,
            due_at: params.due_at,
            status: TaskStatus::Todo,
            parent_task_id: params.parent_task_id,
            dependencies: params.dependencies,
            linked_event_id: params.linked_event_id,
            routine_id: None,
            completed_at: None,
            created_at: now,
            updated_at: now,
        };
        self.repo.upsert_task(&task).await?;
        Ok(task)
    }

    /// Adds `depends_on` as a prerequisite of `task_id`, rejecting cycles in the task DAG.
    pub async fn add_task_dependency(
        &self,
        task_id: TaskId,
        depends_on: TaskId,
    ) -> Result<(), CalendarError> {
        let mut task = self
            .repo
            .get_task(task_id)
            .await?
            .ok_or_else(|| CalendarError::NotFound(format!("task {task_id}")))?;
        if self.repo.get_task(depends_on).await?.is_none() {
            return Err(CalendarError::NotFound(format!(
                "dependency task {depends_on}"
            )));
        }
        if task_id == depends_on || self.would_create_cycle(task_id, depends_on).await? {
            return Err(CalendarError::DependencyCycle {
                task_id: task_id.to_string(),
                depends_on: depends_on.to_string(),
            });
        }
        if !task.dependencies.contains(&depends_on) {
            task.dependencies.push(depends_on);
            task.updated_at = Utc::now();
            self.repo.upsert_task(&task).await?;
        }
        Ok(())
    }

    async fn would_create_cycle(
        &self,
        task_id: TaskId,
        depends_on: TaskId,
    ) -> Result<bool, CalendarError> {
        let mut visited = HashSet::new();
        let mut queue = VecDeque::from([depends_on]);
        while let Some(curr) = queue.pop_front() {
            if curr == task_id {
                return Ok(true);
            }
            if !visited.insert(curr) {
                continue;
            }
            for next_dep in self.repo.list_dependencies(curr).await? {
                queue.push_back(next_dep);
            }
        }
        Ok(false)
    }

    /// Creates a bidirectional link between an existing event and task.
    pub async fn link_event_and_task(
        &self,
        event_id: EventId,
        task_id: TaskId,
    ) -> Result<(), CalendarError> {
        let mut ev = self
            .repo
            .get_event(event_id)
            .await?
            .ok_or_else(|| CalendarError::NotFound(format!("event {event_id}")))?;
        let mut task = self
            .repo
            .get_task(task_id)
            .await?
            .ok_or_else(|| CalendarError::NotFound(format!("task {task_id}")))?;
        ev.linked_task_id = Some(task_id);
        ev.updated_at = Utc::now();
        task.linked_event_id = Some(event_id);
        task.updated_at = Utc::now();
        self.repo.upsert_event(&ev).await?;
        self.repo.upsert_task(&task).await?;
        Ok(())
    }

    /// Lists all persisted tasks.
    pub async fn list_tasks(&self) -> Result<Vec<TaskRecord>, CalendarError> {
        Ok(self.repo.list_tasks().await?)
    }

    /// Deletes a task by ID.
    pub async fn delete_task(&self, id: TaskId) -> Result<(), CalendarError> {
        self.repo.delete_task(id).await?;
        Ok(())
    }

    /// Updates task status with transactional bidirectional Event sync guarded by `origin`.
    pub async fn set_task_status(
        &self,
        task_id: TaskId,
        status: TaskStatus,
        origin: SyncOrigin,
    ) -> Result<(), CalendarError> {
        sync::update_task_status(&self.repo, task_id, status, origin).await
    }

    /// Updates event status with transactional bidirectional Task sync guarded by `origin`.
    pub async fn set_event_status(
        &self,
        event_id: EventId,
        status: EventStatus,
        origin: SyncOrigin,
    ) -> Result<(), CalendarError> {
        sync::update_event_status(&self.repo, event_id, status, origin).await
    }

    /// Creates and validates a recurring routine.
    pub async fn create_routine(
        &self,
        params: CreateRoutineParams,
    ) -> Result<RoutineRecord, CalendarError> {
        validate_rrule(&params.rrule, &params.timezone, params.starts_at)?;
        let now = Utc::now();
        let routine = RoutineRecord {
            id: RoutineId::new(),
            title: params.title,
            description: params.description,
            timezone: params.timezone,
            starts_at: params.starts_at,
            rrule: params.rrule,
            target_kind: params.target_kind,
            default_priority: params.default_priority,
            duration_minutes: params.duration_minutes.clamp(5, 10_080),
            active: true,
            created_at: now,
            updated_at: now,
        };
        self.repo.upsert_routine(&routine).await?;
        Ok(routine)
    }

    /// Lists all configured routines.
    pub async fn list_routines(&self) -> Result<Vec<RoutineRecord>, CalendarError> {
        Ok(self.repo.list_routines().await?)
    }

    /// Deletes a recurring routine by ID, clearing `routine_id` references on materialized items.
    pub async fn delete_routine(&self, id: RoutineId) -> Result<(), CalendarError> {
        if !self.repo.delete_routine(id).await? {
            return Err(CalendarError::NotFound(format!("routine {id}")));
        }
        Ok(())
    }

    /// Activates or pauses a recurring routine by ID.
    pub async fn set_routine_active(
        &self,
        id: RoutineId,
        active: bool,
    ) -> Result<(), CalendarError> {
        if !self.repo.set_routine_active(id, active, Utc::now()).await? {
            return Err(CalendarError::NotFound(format!("routine {id}")));
        }
        Ok(())
    }

    /// Creates a reminder tied to an event or task.
    pub async fn create_reminder(
        &self,
        title: impl Into<String>,
        remind_at: DateTime<Utc>,
        event_id: Option<EventId>,
        task_id: Option<TaskId>,
    ) -> Result<ReminderRecord, CalendarError> {
        let rem = ReminderRecord {
            id: uuid::Uuid::now_v7().to_string(),
            event_id,
            task_id,
            remind_at,
            title: title.into(),
            fired_at: None,
        };
        self.repo.upsert_reminder(&rem).await?;
        Ok(rem)
    }
}

/// Expands recurring and single events from `base_events` that overlap `[window_start, window_end]`.
pub(crate) fn expand_events_in_window(
    base_events: Vec<CalendarEvent>,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
) -> Result<Vec<CalendarEvent>, CalendarError> {
    let mut out = Vec::new();
    for ev in base_events {
        if let Some(ref rule) = ev.rrule {
            let dur = ev
                .ends_at
                .signed_duration_since(ev.starts_at)
                .max(chrono::Duration::zero());
            let search_start = window_start
                .checked_sub_signed(dur)
                .unwrap_or(DateTime::<Utc>::MIN_UTC)
                .max(ev.starts_at);
            if search_start <= window_end {
                let occs = expand_rrule_occurrences(
                    ev.starts_at,
                    &ev.timezone,
                    rule,
                    search_start,
                    window_end,
                    256,
                )?;
                for occ_start in occs {
                    let mut instance = ev.clone();
                    instance.starts_at = occ_start;
                    instance.ends_at = occ_start
                        .checked_add_signed(dur)
                        .unwrap_or(DateTime::<Utc>::MAX_UTC);
                    if instance.ends_at >= window_start && instance.starts_at <= window_end {
                        out.push(instance);
                    }
                }
            }
        } else if ev.ends_at >= window_start && ev.starts_at <= window_end {
            out.push(ev);
        }
    }
    out.sort_by_key(|e| e.starts_at);
    Ok(out)
}
