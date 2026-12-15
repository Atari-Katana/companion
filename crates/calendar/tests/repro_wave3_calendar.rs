//! Pre-fix reproduction tests for Wave 3 `ISS-020` (Calendar service, recurrence, catch-up, and sync).

use chrono::{Duration, TimeZone, Timelike, Utc};
use companion_calendar::{
    CalendarError, CalendarService, CreateEventParams, CreateRoutineParams, CreateTaskParams,
};
use companion_core::{
    EventBus, EventStatus, RoutineTargetKind, SyncOrigin, TaskId, TaskPriority, TaskStatus,
};
use companion_storage::{ChatRepository, Database};

#[tokio::test]
async fn repro_iss020_rrule_subsecond_truncation_misses_first_occurrence() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarService::new(&db, EventBus::new(32));

    let base = Utc
        .with_ymd_and_hms(2026, 6, 15, 10, 0, 0)
        .unwrap()
        .with_nanosecond(500_000_000)
        .unwrap();
    let _routine = cal
        .create_routine(CreateRoutineParams {
            title: "Subsecond Routine".to_owned(),
            description: String::new(),
            timezone: "UTC".to_owned(),
            starts_at: base,
            rrule: "FREQ=DAILY;COUNT=1".to_owned(),
            target_kind: RoutineTargetKind::EventOnly,
            default_priority: TaskPriority::Medium,
            duration_minutes: 30,
        })
        .await
        .expect("create routine");

    let summary = cal
        .run_catchup_tick(base + Duration::seconds(10))
        .await
        .expect("catchup tick");
    assert_eq!(
        summary.materialized_count, 1,
        "routine created with subsecond timestamp must materialize today's first occurrence"
    );
    assert_eq!(cal.list_all_events().await.unwrap().len(), 1);
}

#[tokio::test]
async fn repro_iss020_list_events_in_window_includes_in_progress_recurring_event() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarService::new(&db, EventBus::new(32));

    let start = Utc.with_ymd_and_hms(2026, 6, 1, 14, 0, 0).unwrap();
    let end = start + Duration::hours(1);
    let _ev = cal
        .create_event(CreateEventParams {
            title: "Daily Standup".to_owned(),
            description: String::new(),
            starts_at: start,
            ends_at: end,
            timezone: "UTC".to_owned(),
            rrule: Some("FREQ=DAILY;COUNT=3".to_owned()),
            linked_task_id: None,
        })
        .await
        .expect("create recurring event");

    // Query at 14:15..16:00 while 14:00..15:00 occurrence is currently in progress.
    let in_window = cal
        .list_events_in_window(start + Duration::minutes(15), start + Duration::hours(2))
        .await
        .expect("list_events_in_window");
    assert_eq!(
        in_window.len(),
        1,
        "in-progress recurring event (14:00..15:00 queried at 14:15) must be returned"
    );
    assert_eq!(in_window[0].title, "Daily Standup");
}

#[tokio::test]
async fn repro_iss020_add_task_dependency_rejects_nonexistent_with_not_found() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarService::new(&db, EventBus::new(32));

    let task_a = cal
        .create_task(CreateTaskParams {
            title: "Task A".to_owned(),
            description: String::new(),
            priority: TaskPriority::Medium,
            due_at: None,
            parent_task_id: None,
            dependencies: Vec::new(),
            linked_event_id: None,
        })
        .await
        .expect("task_a");

    let missing_id = TaskId::new();
    let res = cal.add_task_dependency(task_a.id, missing_id).await;
    assert!(
        matches!(res, Err(CalendarError::NotFound(_))),
        "add_task_dependency with nonexistent target must return CalendarError::NotFound, got: {res:?}"
    );
}

#[tokio::test]
async fn repro_iss020_run_catchup_tick_handles_backward_clock_skew() {
    let db = Database::open_in_memory().await.expect("db");
    let chat_repo = ChatRepository::new(db.clone());
    let cal = CalendarService::new(&db, EventBus::new(32));

    let now = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    let _routine = cal
        .create_routine(CreateRoutineParams {
            title: "Clock Skew Routine".to_owned(),
            description: String::new(),
            timezone: "UTC".to_owned(),
            starts_at: now - Duration::days(1),
            rrule: "FREQ=DAILY;COUNT=5".to_owned(),
            target_kind: RoutineTargetKind::EventOnly,
            default_priority: TaskPriority::Medium,
            duration_minutes: 30,
        })
        .await
        .expect("routine");

    let future_cursor = now + Duration::hours(2);
    chat_repo
        .set_app_state(
            "calendar_last_processed_at",
            &format!("\"{}\"", future_cursor.to_rfc3339()),
        )
        .await
        .expect("seed future cursor");

    let res = cal.run_catchup_tick(now).await;
    assert!(
        res.is_ok(),
        "run_catchup_tick must tolerate backward clock skew (last_processed > now), got: {res:?}"
    );
}

#[tokio::test]
async fn repro_iss020_update_event_status_scheduled_noop_preserves_in_progress_task() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarService::new(&db, EventBus::new(32));

    let start = Utc.with_ymd_and_hms(2026, 6, 15, 15, 0, 0).unwrap();
    let ev = cal
        .create_event(CreateEventParams {
            title: "Focus Block".to_owned(),
            description: String::new(),
            starts_at: start,
            ends_at: start + Duration::hours(1),
            timezone: "UTC".to_owned(),
            rrule: None,
            linked_task_id: None,
        })
        .await
        .expect("event");
    let task = cal
        .create_task(CreateTaskParams {
            title: "Focus Task".to_owned(),
            description: String::new(),
            priority: TaskPriority::High,
            due_at: None,
            parent_task_id: None,
            dependencies: Vec::new(),
            linked_event_id: None,
        })
        .await
        .expect("task");
    cal.link_event_and_task(ev.id, task.id).await.expect("link");

    cal.set_task_status(task.id, TaskStatus::InProgress, SyncOrigin::Direct)
        .await
        .expect("set InProgress");

    // Re-setting event to Scheduled (Scheduled -> Scheduled) must NOT reset InProgress -> Todo.
    cal.set_event_status(ev.id, EventStatus::Scheduled, SyncOrigin::Direct)
        .await
        .expect("set Scheduled");

    let reloaded = cal
        .list_tasks()
        .await
        .unwrap()
        .into_iter()
        .find(|t| t.id == task.id)
        .expect("task exists");
    assert_eq!(
        reloaded.status,
        TaskStatus::InProgress,
        "Scheduled -> Scheduled sync must preserve linked task's InProgress status"
    );
}
