# Design Spec: `crates/calendar` — Calendar, Routines & Task Management

## 1. Responsibilities & Boundaries
- Full SQLite-backed scheduling engine supporting RFC 5545 `RRULE` recurrences, IANA timezones (`chrono-tz`), DST transitions, reminders, downtime catch-up processing, Tasks (with subtasks and DAG dependencies), Routines, and transactional bidirectional Event <-> Task completion sync.
- Driven by a 5-minute `HeartbeatService` subscriber (`calendar_processor`) plus immediate UI/Rig tool mutations.

## 2. RFC 5545 Recurrence, Timezones & DST (`recurrence.rs`)

- Parses and validates `rrule::RRuleSet` paired with `chrono_tz::Tz` start timestamps (`DTSTART;TZID=...`).
- **DST Handling:**
  - Spring-forward nonexistent local times (e.g., 02:30 on DST transition day) resolve consistently via `chrono_tz`'s `LocalResult::None` -> advance to valid post-gap boundary.
  - Fall-back ambiguous local times resolve deterministically via `.earliest()`.
- **Catch-Up After Sleep / Downtime:**
  - `app_state` persists `calendar_last_processed_at`.
  - On startup and every 5-minute heartbeat tick, `process_window(last_processed_at, now)` evaluates missed reminders and due routine occurrences cleanly in a bounded window without emitting duplicate materializations.

## 3. Tasks, Dependencies & Routines

- **Tasks:** `id`, `title`, `description`, `priority` (`Low | Medium | High | Critical`), `due_at`, `status` (`Todo | InProgress | Blocked | Done | Cancelled`), `parent_task_id` (subtasks), `dependencies` (`task_dependencies` checked for cycles on insert), `linked_event_id`, `routine_id`, `completed_at`.
- **Routines:** Define `rrule`, `timezone`, and `target_kind` (`EventOnly | TaskOnly | Both`).
  - Materialization creates `calendar_events` and/or `tasks` keyed by `(routine_id, occurrence_timestamp)` inside SQLite unique/idempotency guards so repeated heartbeat ticks or catch-up runs never create duplicates.

## 4. Bidirectional Event <-> Task Completion Sync (`sync.rs`)

When a Task is linked to a Calendar Event (`linked_event_id` <-> `linked_task_id`):
- Completing the Task (`status = Done`) updates the linked Event's `status = Completed` **inside the same SQLite transaction**.
- Completing/cancelling the linked Event updates the linked Task's `status` and `completed_at` **inside the same SQLite transaction**.
- **Loop Prevention:** Sync mutations take an explicit `SyncOrigin { Direct | Propagated(SyncGuardToken) }` parameter and never re-emit or re-enter propagation when `SyncOrigin::Propagated`.

## 5. Conversational Context & GPUI Views

- **Context Injection:** `crates/context` queries upcoming/overdue tasks and events within a configurable horizon (e.g. next 24h + overdue) into `[UPCOMING SCHEDULE]`.
- **GPUI Views (`crates/ui/src/calendar/`):** Day grid, Week grid, Agenda timeline, Task list (with subtask indentation, dependency badges, priority pills), and modal/inline editors for Events (RRULE builder + timezone picker), Tasks, Routines, and Reminders.
- **Rig CRUD Tools:** Exposed in `crates/agents` for listing, creating, updating, completing, and deleting events, tasks, and routines.
