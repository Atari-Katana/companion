-- Phase 4 schema: Calendar events, tasks with DAG dependencies, routines, idempotent materializations, reminders

CREATE TABLE IF NOT EXISTS calendar_events (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    starts_at TEXT NOT NULL,
    ends_at TEXT NOT NULL,
    timezone TEXT NOT NULL,
    rrule TEXT,
    status TEXT NOT NULL DEFAULT 'scheduled',
    linked_task_id TEXT,
    routine_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_calendar_events_starts ON calendar_events(starts_at ASC);

CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    priority TEXT NOT NULL DEFAULT 'medium',
    due_at TEXT,
    status TEXT NOT NULL DEFAULT 'todo',
    parent_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    linked_event_id TEXT,
    routine_id TEXT,
    completed_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tasks_status_due ON tasks(status, due_at ASC);

CREATE TABLE IF NOT EXISTS task_dependencies (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, depends_on_task_id),
    CHECK (task_id != depends_on_task_id)
);

CREATE TABLE IF NOT EXISTS routines (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    timezone TEXT NOT NULL,
    starts_at TEXT NOT NULL,
    rrule TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    default_priority TEXT NOT NULL DEFAULT 'medium',
    duration_minutes INTEGER NOT NULL DEFAULT 30,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS routine_materializations (
    routine_id TEXT NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
    occurrence_key TEXT NOT NULL,
    event_id TEXT,
    task_id TEXT,
    materialized_at TEXT NOT NULL,
    PRIMARY KEY (routine_id, occurrence_key)
);

CREATE TABLE IF NOT EXISTS reminders (
    id TEXT PRIMARY KEY,
    event_id TEXT REFERENCES calendar_events(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    remind_at TEXT NOT NULL,
    title TEXT NOT NULL,
    fired_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_reminders_due ON reminders(fired_at, remind_at ASC);
