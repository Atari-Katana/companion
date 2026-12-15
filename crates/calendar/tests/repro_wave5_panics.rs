//! Pre-fix reproduction tests for Wave 5 `ISS-032` (Calendar chrono overflow/underflow panics).

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use companion_calendar::recurrence::{expand_rrule_occurrences, validate_rrule};
use companion_calendar::{CalendarService, CreateRoutineParams};
use companion_core::{
    CalendarEvent, EventBus, EventId, EventStatus, RoutineTargetKind, TaskPriority,
};
use companion_storage::{CalendarRepository, Database};

#[tokio::test]
async fn repro_iss032_list_events_in_window_extreme_bounds_does_not_panic() {
    let db = Database::open_in_memory().await.expect("db");
    let repo = CalendarRepository::new(db.clone());
    let cal = CalendarService::new(&db, EventBus::new(16));

    let start = Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap();
    let end = Utc.with_ymd_and_hms(9999, 12, 31, 0, 0, 0).unwrap();
    let now = Utc::now();
    let ev = CalendarEvent {
        id: EventId::new(),
        title: "Long Span".to_owned(),
        description: String::new(),
        starts_at: start,
        ends_at: end,
        timezone: "UTC".to_owned(),
        rrule: Some("FREQ=YEARLY;COUNT=1".to_owned()),
        status: EventStatus::Scheduled,
        linked_task_id: None,
        routine_id: None,
        created_at: now,
        updated_at: now,
    };
    repo.upsert_event(&ev).await.expect("insert");

    // Pre-fix: panics on `(window_start - dur)` underflow when window_start is near MIN_UTC
    let _ = cal
        .list_events_in_window(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC)
        .await
        .expect("extreme window query must not panic");
}

#[tokio::test]
async fn repro_iss032_routine_and_horizon_extreme_durations_do_not_panic() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarService::new(&db, EventBus::new(16));
    let base = Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap();

    let r = cal
        .create_routine(CreateRoutineParams {
            title: "Extreme Duration Routine".to_owned(),
            description: String::new(),
            timezone: "UTC".to_owned(),
            starts_at: base,
            rrule: "FREQ=DAILY;COUNT=1".to_owned(),
            target_kind: RoutineTargetKind::EventOnly,
            default_priority: TaskPriority::Medium,
            duration_minutes: i64::MAX,
        })
        .await
        .expect("create routine");
    assert!(r.duration_minutes > 0);

    // Pre-fix: panics in catchup::materialize_single (`Duration::minutes(r.duration_minutes)`)
    let _ = cal
        .run_catchup_tick(base + chrono::Duration::seconds(5))
        .await
        .expect("catchup must not panic");

    // Pre-fix: panics in format_upcoming_schedule (`Duration::hours(horizon_hours)`)
    let _ = cal
        .format_upcoming_schedule(base, i64::MAX)
        .await
        .expect("format schedule must not panic");
}

#[tokio::test]
async fn repro_iss032_non_utc_extreme_bounds_and_catchup_min_utc() {
    let db = Database::open_in_memory().await.expect("db");
    let repo = CalendarRepository::new(db.clone());
    let cal = CalendarService::new(&db, EventBus::new(16));
    let now = Utc::now();

    for tz in ["Asia/Tokyo", "America/New_York"] {
        validate_rrule("FREQ=DAILY", tz, DateTime::<Utc>::MIN_UTC)
            .expect("validate_rrule at MIN_UTC must not panic");
        validate_rrule("FREQ=DAILY", tz, DateTime::<Utc>::MAX_UTC)
            .expect("validate_rrule at MAX_UTC must not panic");

        let occs_far = expand_rrule_occurrences(
            Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap(),
            tz,
            "FREQ=DAILY",
            DateTime::<Utc>::MAX_UTC - TimeDelta::days(5),
            DateTime::<Utc>::MAX_UTC,
            32,
        )
        .expect("far unbounded expansion must return cleanly");
        assert!(occs_far.is_empty());

        let _ = expand_rrule_occurrences(
            DateTime::<Utc>::MIN_UTC,
            tz,
            "FREQ=YEARLY;COUNT=1",
            DateTime::<Utc>::MIN_UTC,
            DateTime::<Utc>::MAX_UTC,
            32,
        )
        .expect("MIN_UTC..MAX_UTC expansion must not panic");

        let ev_unbounded = CalendarEvent {
            id: EventId::new(),
            title: format!("Unbounded {tz}"),
            description: String::new(),
            starts_at: Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap(),
            ends_at: Utc.with_ymd_and_hms(1970, 1, 1, 1, 0, 0).unwrap(),
            timezone: tz.to_owned(),
            rrule: Some("FREQ=DAILY".to_owned()),
            status: EventStatus::Scheduled,
            linked_task_id: None,
            routine_id: None,
            created_at: now,
            updated_at: now,
        };
        let ev_min = CalendarEvent {
            id: EventId::new(),
            title: format!("Min {tz}"),
            description: String::new(),
            starts_at: Utc.with_ymd_and_hms(0, 1, 1, 0, 0, 0).unwrap(),
            ends_at: Utc.with_ymd_and_hms(0, 1, 1, 1, 0, 0).unwrap(),
            timezone: tz.to_owned(),
            rrule: Some("FREQ=YEARLY;COUNT=1".to_owned()),
            status: EventStatus::Scheduled,
            linked_task_id: None,
            routine_id: None,
            created_at: now,
            updated_at: now,
        };
        repo.upsert_event(&ev_unbounded).await.unwrap();
        repo.upsert_event(&ev_min).await.unwrap();
    }

    let _ = cal
        .list_events_in_window(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC)
        .await
        .expect("non-UTC MIN..MAX window must not panic");
    let _ = cal
        .list_events_in_window(
            DateTime::<Utc>::MAX_UTC - TimeDelta::hours(2),
            DateTime::<Utc>::MAX_UTC,
        )
        .await
        .expect("non-UTC near-MAX window must not panic");

    cal.run_catchup_tick(DateTime::<Utc>::MIN_UTC)
        .await
        .expect("run_catchup_tick(MIN_UTC) must not panic");
}
