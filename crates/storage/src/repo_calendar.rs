//! Transactional SQLite repository for calendar events, tasks, routines, materializations, and reminders.
//!
//! 1. Responsibility: Provides atomic persistence and transactional bidirectional sync updates.
//! 2. Why it exists: Ensures idempotent routine materialization and loop-free event/task completion sync.
//! 3. Architectural boundaries: Infrastructure repository; only SQLite persistence logic.
//! 4. Dependencies: `sqlx`, `chrono`, `companion-core`, `crate::{error,pool,repo_calendar_codec}`.
//! 5. Relationships: Called by `crates/calendar`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use companion_core::{
    CalendarEvent, EventId, EventStatus, ReminderRecord, RoutineId, RoutineRecord, TaskId,
    TaskRecord, TaskStatus,
};
use sqlx::Row;

use crate::error::StorageError;
use crate::pool::Database;
use crate::repo_calendar_codec::{
    decode_event_row, decode_reminder_row, decode_routine_row, decode_task_row, insert_event_tx,
    insert_task_tx, parse_id,
};

/// SQLite repository managing Phase 4 calendar, routine, task, and reminder tables.
#[derive(Debug, Clone)]
pub struct CalendarRepository {
    db: Database,
}

impl CalendarRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Inserts or replaces a calendar event transactionally.
    pub async fn upsert_event(&self, ev: &CalendarEvent) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        insert_event_tx(&mut tx, ev).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Lists all calendar events ordered by `starts_at ASC`.
    pub async fn list_events(&self) -> Result<Vec<CalendarEvent>, StorageError> {
        self.fetch_events(
            "SELECT id, title, description, starts_at, ends_at, timezone, rrule, status,
                    linked_task_id, routine_id, created_at, updated_at
             FROM calendar_events ORDER BY starts_at ASC",
        )
        .await
    }

    /// Lists scheduled calendar events (`status = 'scheduled'`) ordered by `starts_at ASC`.
    pub async fn list_scheduled_events(&self) -> Result<Vec<CalendarEvent>, StorageError> {
        self.fetch_events(
            "SELECT id, title, description, starts_at, ends_at, timezone, rrule, status,
                    linked_task_id, routine_id, created_at, updated_at
             FROM calendar_events WHERE status = 'scheduled' ORDER BY starts_at ASC",
        )
        .await
    }

    async fn fetch_events(&self, sql: &str) -> Result<Vec<CalendarEvent>, StorageError> {
        let rows = sqlx::query(sql).fetch_all(self.db.pool()).await?;
        rows.iter().map(decode_event_row).collect()
    }

    /// Fetches a single calendar event by ID.
    pub async fn get_event(&self, id: EventId) -> Result<Option<CalendarEvent>, StorageError> {
        let row = sqlx::query(
            "SELECT id, title, description, starts_at, ends_at, timezone, rrule, status,
                    linked_task_id, routine_id, created_at, updated_at
             FROM calendar_events WHERE id = ?1",
        )
        .bind(id.to_string())
        .fetch_optional(self.db.pool())
        .await?;
        row.as_ref().map(decode_event_row).transpose()
    }

    /// Deletes a calendar event by ID and clears any linked task reference atomically.
    pub async fn delete_event(&self, id: EventId) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let id_str = id.to_string();
        sqlx::query("UPDATE tasks SET linked_event_id = NULL WHERE linked_event_id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM calendar_events WHERE id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Inserts or updates a task and its dependency edges transactionally.
    pub async fn upsert_task(&self, task: &TaskRecord) -> Result<(), StorageError> {
        if task.dependencies.contains(&task.id) {
            return Err(StorageError::InvalidOperation(format!(
                "task {} cannot depend on itself",
                task.id
            )));
        }
        let mut seen = std::collections::HashSet::with_capacity(task.dependencies.len());
        let mut tx = self.db.pool().begin().await?;
        insert_task_tx(&mut tx, task).await?;
        sqlx::query("DELETE FROM task_dependencies WHERE task_id = ?1")
            .bind(task.id.to_string())
            .execute(&mut *tx)
            .await?;
        for dep in &task.dependencies {
            if !seen.insert(*dep) {
                continue;
            }
            sqlx::query(
                "INSERT INTO task_dependencies (task_id, depends_on_task_id) VALUES (?1, ?2)",
            )
            .bind(task.id.to_string())
            .bind(dep.to_string())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Fetches a single task with its dependency list.
    pub async fn get_task(&self, id: TaskId) -> Result<Option<TaskRecord>, StorageError> {
        let row = sqlx::query(
            "SELECT id, title, description, priority, due_at, status, parent_task_id,
                    linked_event_id, routine_id, completed_at, created_at, updated_at
             FROM tasks WHERE id = ?1",
        )
        .bind(id.to_string())
        .fetch_optional(self.db.pool())
        .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let deps = self.list_dependencies(id).await?;
        Ok(Some(decode_task_row(&r, deps)?))
    }

    /// Lists all tasks ordered by due date and priority.
    pub async fn list_tasks(&self) -> Result<Vec<TaskRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, title, description, priority, due_at, status, parent_task_id,
                    linked_event_id, routine_id, completed_at, created_at, updated_at
             FROM tasks ORDER BY COALESCE(due_at, '9999-12-31T23:59:59Z') ASC, created_at ASC",
        )
        .fetch_all(self.db.pool())
        .await?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let dep_rows = sqlx::query("SELECT task_id, depends_on_task_id FROM task_dependencies")
            .fetch_all(self.db.pool())
            .await?;
        let mut deps_map: HashMap<TaskId, Vec<TaskId>> = HashMap::new();
        for dr in dep_rows {
            let tid_str: String = dr.try_get(0)?;
            let dep_str: String = dr.try_get(1)?;
            let tid = parse_id::<TaskId>("task_dependencies.task_id", &tid_str)?;
            let dep_id = parse_id::<TaskId>("task_dependencies.depends_on_task_id", &dep_str)?;
            deps_map.entry(tid).or_default().push(dep_id);
        }
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let tid_str: String = r.try_get("id")?;
            let tid = parse_id::<TaskId>("tasks.id", &tid_str)?;
            let deps = deps_map.remove(&tid).unwrap_or_default();
            out.push(decode_task_row(r, deps)?);
        }
        Ok(out)
    }

    /// Lists open tasks (`status NOT IN ('done', 'cancelled')`) without querying `task_dependencies`.
    pub async fn list_open_tasks_shallow(&self) -> Result<Vec<TaskRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, title, description, priority, due_at, status, parent_task_id,
                    linked_event_id, routine_id, completed_at, created_at, updated_at
             FROM tasks
             WHERE status NOT IN ('done', 'cancelled')
             ORDER BY COALESCE(due_at, '9999-12-31T23:59:59Z') ASC, created_at ASC",
        )
        .fetch_all(self.db.pool())
        .await?;
        rows.iter()
            .map(|r| decode_task_row(r, Vec::new()))
            .collect()
    }

    /// Lists dependency IDs that `task_id` blocks on.
    pub async fn list_dependencies(&self, task_id: TaskId) -> Result<Vec<TaskId>, StorageError> {
        let rows =
            sqlx::query("SELECT depends_on_task_id FROM task_dependencies WHERE task_id = ?1")
                .bind(task_id.to_string())
                .fetch_all(self.db.pool())
                .await?;
        rows.into_iter()
            .map(|r| {
                let s: String = r.try_get("depends_on_task_id")?;
                parse_id::<TaskId>("task_dependencies.depends_on_task_id", &s)
            })
            .collect()
    }

    /// Deletes a task by ID and clears any linked event reference atomically.
    pub async fn delete_task(&self, id: TaskId) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let id_str = id.to_string();
        sqlx::query("UPDATE calendar_events SET linked_task_id = NULL WHERE linked_task_id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM tasks WHERE id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Inserts or updates a routine record without cascading child deletes.
    pub async fn upsert_routine(&self, routine: &RoutineRecord) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO routines (
                id, title, description, timezone, starts_at, rrule, target_kind,
                default_priority, duration_minutes, active, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(id) DO UPDATE SET
                title = excluded.title, description = excluded.description,
                timezone = excluded.timezone, starts_at = excluded.starts_at,
                rrule = excluded.rrule, target_kind = excluded.target_kind,
                default_priority = excluded.default_priority,
                duration_minutes = excluded.duration_minutes, active = excluded.active,
                updated_at = excluded.updated_at",
        )
        .bind(routine.id.to_string())
        .bind(&routine.title)
        .bind(&routine.description)
        .bind(&routine.timezone)
        .bind(routine.starts_at.to_rfc3339())
        .bind(&routine.rrule)
        .bind(routine.target_kind.as_str())
        .bind(routine.default_priority.as_str())
        .bind(routine.duration_minutes)
        .bind(i64::from(routine.active))
        .bind(routine.created_at.to_rfc3339())
        .bind(routine.updated_at.to_rfc3339())
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    /// Lists all active or inactive routines.
    pub async fn list_routines(&self) -> Result<Vec<RoutineRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, title, description, timezone, starts_at, rrule, target_kind,
                    default_priority, duration_minutes, active, created_at, updated_at
             FROM routines ORDER BY created_at ASC",
        )
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_routine_row).collect()
    }

    /// Transactionally clears `routine_id` references on events/tasks and deletes `routines` row `id`.
    /// Returns `false` if no routine with `id` existed.
    pub async fn delete_routine(&self, id: RoutineId) -> Result<bool, StorageError> {
        let id_str = id.to_string();
        let mut tx = self.db.pool().begin().await?;
        sqlx::query("UPDATE calendar_events SET routine_id = NULL WHERE routine_id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE tasks SET routine_id = NULL WHERE routine_id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        let res = sqlx::query("DELETE FROM routines WHERE id = ?1")
            .bind(&id_str)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }

    /// Toggles `active` on routine `id`. Returns `false` if no routine with `id` existed.
    pub async fn set_routine_active(
        &self,
        id: RoutineId,
        active: bool,
        now: DateTime<Utc>,
    ) -> Result<bool, StorageError> {
        let res = sqlx::query("UPDATE routines SET active = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id.to_string())
            .bind(i64::from(active))
            .bind(now.to_rfc3339())
            .execute(self.db.pool())
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Atomically materializes an event and/or task for `(routine_id, occurrence_key)` only if not already materialized.
    /// Returns `true` if newly materialized or `false` if this occurrence was already materialized earlier.
    pub async fn materialize_routine_occurrence(
        &self,
        routine_id: RoutineId,
        occurrence_key: &str,
        event: Option<&CalendarEvent>,
        task: Option<&TaskRecord>,
        now: DateTime<Utc>,
    ) -> Result<bool, StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO routine_materializations (
                routine_id, occurrence_key, event_id, task_id, materialized_at
            ) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(routine_id.to_string())
        .bind(occurrence_key)
        .bind(event.map(|e| e.id.to_string()))
        .bind(task.map(|t| t.id.to_string()))
        .bind(now.to_rfc3339())
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(false);
        }
        if let Some(ev) = event {
            insert_event_tx(&mut tx, ev).await?;
        }
        if let Some(t) = task {
            insert_task_tx(&mut tx, t).await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Inserts or updates a reminder row.
    pub async fn upsert_reminder(&self, rem: &ReminderRecord) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO reminders (id, event_id, task_id, remind_at, title, fired_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                event_id = excluded.event_id, task_id = excluded.task_id,
                remind_at = excluded.remind_at, title = excluded.title,
                fired_at = excluded.fired_at",
        )
        .bind(&rem.id)
        .bind(rem.event_id.map(|id| id.to_string()))
        .bind(rem.task_id.map(|id| id.to_string()))
        .bind(rem.remind_at.to_rfc3339())
        .bind(&rem.title)
        .bind(rem.fired_at.map(|d| d.to_rfc3339()))
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    /// Lists due unfired reminders (`fired_at IS NULL AND remind_at <= now`).
    pub async fn list_due_reminders(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<ReminderRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, event_id, task_id, remind_at, title, fired_at
             FROM reminders WHERE fired_at IS NULL AND remind_at <= ?1 ORDER BY remind_at ASC",
        )
        .bind(now.to_rfc3339())
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_reminder_row).collect()
    }

    /// Marks a reminder as fired so catch-up runs never fire it twice.
    pub async fn mark_reminder_fired(
        &self,
        id: &str,
        fired_at: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        sqlx::query("UPDATE reminders SET fired_at = ?2 WHERE id = ?1")
            .bind(id)
            .bind(fired_at.to_rfc3339())
            .execute(self.db.pool())
            .await?;
        Ok(())
    }

    /// Updates a task status and optionally its linked calendar event inside ONE SQLite transaction.
    pub async fn update_task_status_tx(
        &self,
        task_id: TaskId,
        new_status: TaskStatus,
        linked_event: Option<(EventId, EventStatus)>,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        let completed_at = (new_status == TaskStatus::Done).then_some(ts.clone());
        let mut tx = self.db.pool().begin().await?;
        let res = sqlx::query(
            "UPDATE tasks SET status = ?2, completed_at = ?3, updated_at = ?4 WHERE id = ?1",
        )
        .bind(task_id.to_string())
        .bind(new_status.as_str())
        .bind(completed_at)
        .bind(&ts)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "task {task_id} not found"
            )));
        }
        if let Some((ev_id, ev_status)) = linked_event {
            sqlx::query("UPDATE calendar_events SET status = ?2, updated_at = ?3 WHERE id = ?1")
                .bind(ev_id.to_string())
                .bind(ev_status.as_str())
                .bind(&ts)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Updates a calendar event status and optionally its linked task inside ONE SQLite transaction.
    pub async fn update_event_status_tx(
        &self,
        event_id: EventId,
        new_status: EventStatus,
        linked_task: Option<(TaskId, TaskStatus)>,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        let mut tx = self.db.pool().begin().await?;
        let res =
            sqlx::query("UPDATE calendar_events SET status = ?2, updated_at = ?3 WHERE id = ?1")
                .bind(event_id.to_string())
                .bind(new_status.as_str())
                .bind(&ts)
                .execute(&mut *tx)
                .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "event {event_id} not found"
            )));
        }
        if let Some((t_id, t_status)) = linked_task {
            let completed_at = (t_status == TaskStatus::Done).then_some(ts.clone());
            sqlx::query(
                "UPDATE tasks SET status = ?2, completed_at = ?3, updated_at = ?4 WHERE id = ?1",
            )
            .bind(t_id.to_string())
            .bind(t_status.as_str())
            .bind(completed_at)
            .bind(&ts)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
