//! Integration tests verifying RFC 5545 recurrence, DST transitions, catch-up, DAG cycles, and bidirectional sync.

use chrono::{NaiveDate, TimeZone, Utc};
use dreadnought_calendar::{
    CalendarError, CalendarService, CreateEventParams, CreateRoutineParams, CreateTaskParams,
    expand_rrule_occurrences, parse_timezone, resolve_local_datetime,
};
use dreadnought_core::{
    EventBus, EventStatus, RoutineTargetKind, SyncOrigin, TaskPriority, TaskStatus,
};
use dreadnought_storage::Database;

#[test]
fn dst_spring_forward_and_fallback_resolve_deterministically() {
    let ny = parse_timezone("America/New_York").expect("valid tz");

    // 2026-03-08 02:30 does not exist in America/New_York (jumps 02:00 EST -> 03:00 EDT).
    let spring_gap = NaiveDate::from_ymd_opt(2026, 3, 8)
        .unwrap()
        .and_hms_opt(2, 30, 0)
        .unwrap();
    let resolved_spring = resolve_local_datetime(ny, spring_gap);
    assert_eq!(resolved_spring.hour(), 3);

    // 2026-11-01 01:30 occurs twice (EDT then EST); earliest (-04:00) is selected.
    let fall_overlap = NaiveDate::from_ymd_opt(2026, 11, 1)
        .unwrap()
        .and_hms_opt(1, 30, 0)
        .unwrap();
    let resolved_fall = resolve_local_datetime(ny, fall_overlap);
    assert_eq!(resolved_fall.format("%:z").to_string(), "-04:00");
}

use chrono::Timelike;

#[test]
fn rrule_expands_accurately_across_window() {
    let start = Utc.with_ymd_and_hms(2026, 4, 1, 14, 0, 0).unwrap();
    let end = Utc.with_ymd_and_hms(2026, 4, 5, 14, 0, 0).unwrap();
    let occs = expand_rrule_occurrences(
        start,
        "America/New_York",
        "FREQ=DAILY;INTERVAL=1",
        start,
        end,
        32,
    )
    .expect("expand");
    assert_eq!(occs.len(), 5);
}

#[tokio::test]
async fn routine_catchup_is_duplicate_free_and_sync_is_transactional() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(32);
    let cal = CalendarService::new(&db, bus);

    let anchor = Utc.with_ymd_and_hms(2026, 5, 1, 9, 0, 0).unwrap();
    let _routine = cal
        .create_routine(CreateRoutineParams {
            title: "Daily Standup".to_owned(),
            description: "Sync blockers".to_owned(),
            timezone: "UTC".to_owned(),
            starts_at: anchor,
            rrule: "FREQ=DAILY;COUNT=3".to_owned(),
            target_kind: RoutineTargetKind::Both,
            default_priority: TaskPriority::High,
            duration_minutes: 15,
        })
        .await
        .expect("routine");

    // Downtime catch-up spanning 3 days materializes 3 events + 3 tasks.
    let after_three_days = anchor + chrono::Duration::days(2) + chrono::Duration::hours(1);
    let first_pass = cal
        .process_window(anchor - chrono::Duration::minutes(1), after_three_days)
        .await
        .expect("catchup 1");
    assert_eq!(first_pass.materialized_count, 3);

    // Repeating exact same window MUST NOT create duplicates.
    let second_pass = cal
        .process_window(anchor - chrono::Duration::minutes(1), after_three_days)
        .await
        .expect("catchup 2");
    assert_eq!(second_pass.materialized_count, 0);

    let events = cal.list_all_events().await.unwrap();
    let tasks = cal.list_tasks().await.unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(tasks.len(), 3);

    // Bidirectional sync: completing materialized task marks its linked event Completed atomically.
    let task0 = &tasks[0];
    let linked_ev_id = task0.linked_event_id.expect("linked event");
    cal.set_task_status(task0.id, TaskStatus::Done, SyncOrigin::Direct)
        .await
        .expect("complete task");
    let ev_after = cal
        .list_all_events()
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.id == linked_ev_id)
        .unwrap();
    assert_eq!(ev_after.status, EventStatus::Completed);

    // Reverse direction: reopening linked event reopens the task, and Propagated guard prevents loops.
    cal.set_event_status(linked_ev_id, EventStatus::Scheduled, SyncOrigin::Direct)
        .await
        .expect("reopen event");
    let task_reopened = cal
        .list_tasks()
        .await
        .unwrap()
        .into_iter()
        .find(|t| t.id == task0.id)
        .unwrap();
    assert_eq!(task_reopened.status, TaskStatus::Todo);

    cal.set_task_status(task0.id, TaskStatus::Done, SyncOrigin::Propagated)
        .await
        .expect("propagated update");
    let ev_unchanged = cal
        .list_all_events()
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.id == linked_ev_id)
        .unwrap();
    assert_eq!(ev_unchanged.status, EventStatus::Scheduled);

    // Task DAG cycle prevention: A -> B -> A rejected!
    let t_a = cal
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
        .unwrap();
    let t_b = cal
        .create_task(CreateTaskParams {
            title: "Task B".to_owned(),
            description: String::new(),
            priority: TaskPriority::Medium,
            due_at: None,
            parent_task_id: None,
            dependencies: vec![t_a.id],
            linked_event_id: None,
        })
        .await
        .unwrap();
    let cyc_err = cal
        .add_task_dependency(t_a.id, t_b.id)
        .await
        .expect_err("cycle rejected");
    assert!(matches!(cyc_err, CalendarError::DependencyCycle { .. }));

    // Upcoming schedule formatting & reminders
    let ev = cal
        .create_event(CreateEventParams {
            title: "Architecture Review".to_owned(),
            description: String::new(),
            starts_at: anchor + chrono::Duration::days(5),
            ends_at: anchor + chrono::Duration::days(5) + chrono::Duration::hours(1),
            timezone: "UTC".to_owned(),
            rrule: None,
            linked_task_id: None,
        })
        .await
        .unwrap();
    let sched = cal
        .format_upcoming_schedule(
            anchor + chrono::Duration::days(5) - chrono::Duration::hours(1),
            24,
        )
        .await
        .unwrap();
    assert!(sched.contains("Architecture Review"));
    let _ = ev;
}
