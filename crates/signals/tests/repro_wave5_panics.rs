//! Pre-fix reproduction tests for Wave 5 `ISS-032` (Signals chrono overflow panics).

use chrono::{DateTime, TimeZone, Utc};
use companion_core::{
    CalendarEvent, EventBus, EventId, EventStatus, QuietHoursConfig, SignalScope, SignalSeverity,
};
use companion_signals::SignalService;
use companion_storage::{CalendarRepository, Database};

#[tokio::test]
async fn repro_iss032_create_custom_huge_expiry_does_not_panic() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = SignalService::new(&db, EventBus::new(16), QuietHoursConfig::default());
    // Pre-fix: panics inside chrono::Duration::minutes(i64::MAX)
    let res = svc
        .create_custom(
            SignalScope::Global,
            "Extreme expiry".to_owned(),
            "Overflow check".to_owned(),
            SignalSeverity::Advisory,
            Some(i64::MAX),
            "test",
        )
        .await;
    let outcome = res.expect("bounded/checked expiry must succeed without panic");
    let created = outcome.signal.expect("signal created");
    assert!(created.expires_at.is_some());
}

#[tokio::test]
async fn repro_iss032_evaluate_tick_extreme_now_does_not_panic() {
    let db = Database::open_in_memory().await.expect("db");
    let cal_repo = CalendarRepository::new(db.clone());
    let svc = SignalService::new(&db, EventBus::new(16), QuietHoursConfig::default());
    let start = Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap();
    let end = Utc.with_ymd_and_hms(9999, 12, 31, 0, 0, 0).unwrap();
    let ev = CalendarEvent {
        id: EventId::new(),
        title: "Long Recurring".to_owned(),
        description: String::new(),
        starts_at: start,
        ends_at: end,
        timezone: "UTC".to_owned(),
        rrule: Some("FREQ=YEARLY;COUNT=1".to_owned()),
        status: EventStatus::Scheduled,
        linked_task_id: None,
        routine_id: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    cal_repo.upsert_event(&ev).await.expect("insert event");

    // Pre-fix: panics in evaluator (`now + Duration::minutes(35)` near MAX_UTC or `now - dur` near MIN_UTC)
    let _ = svc.evaluate_tick(DateTime::<Utc>::MAX_UTC, None).await;
    let _ = svc.evaluate_tick(DateTime::<Utc>::MIN_UTC, None).await;
}

#[tokio::test]
async fn repro_iss032_evaluate_tick_non_utc_extreme_bounds_does_not_panic() {
    let db = Database::open_in_memory().await.expect("db");
    let cal_repo = CalendarRepository::new(db.clone());
    let svc = SignalService::new(&db, EventBus::new(16), QuietHoursConfig::default());
    let now = Utc::now();

    for tz in ["Asia/Tokyo", "America/New_York"] {
        let ev_long_unbounded = CalendarEvent {
            id: EventId::new(),
            title: format!("Unbounded {tz}"),
            description: String::new(),
            starts_at: Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap(),
            ends_at: Utc.with_ymd_and_hms(9999, 12, 31, 0, 0, 0).unwrap(),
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
        let ev_max = CalendarEvent {
            id: EventId::new(),
            title: format!("Max {tz}"),
            description: String::new(),
            starts_at: Utc.with_ymd_and_hms(9999, 12, 31, 21, 59, 59).unwrap(),
            ends_at: Utc.with_ymd_and_hms(9999, 12, 31, 23, 59, 59).unwrap(),
            timezone: tz.to_owned(),
            rrule: Some("FREQ=YEARLY;COUNT=1".to_owned()),
            status: EventStatus::Scheduled,
            linked_task_id: None,
            routine_id: None,
            created_at: now,
            updated_at: now,
        };
        cal_repo.upsert_event(&ev_long_unbounded).await.unwrap();
        cal_repo.upsert_event(&ev_min).await.unwrap();
        cal_repo.upsert_event(&ev_max).await.unwrap();
    }

    svc.evaluate_tick(DateTime::<Utc>::MIN_UTC, None)
        .await
        .expect("MIN_UTC evaluate_tick must succeed");
    svc.evaluate_tick(DateTime::<Utc>::MAX_UTC, None)
        .await
        .expect("MAX_UTC evaluate_tick must succeed");
}
