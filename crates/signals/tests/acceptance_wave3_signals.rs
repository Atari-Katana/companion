//! Wave 3 Stage B acceptance tests for `crates/signals` (`ISS-021`).

use chrono::{Duration, TimeZone, Utc};
use companion_core::{
    CalendarEvent, DomainEvent, EventBus, EventId, EventStatus, SignalKind, SignalScope,
    SignalSeverity, SignalState, SourceRef, TaskId,
};
use companion_signals::{SignalDraft, SignalService, TransitionAction, handle_domain_event};
use companion_storage::{CalendarRepository, Database, SignalRepository};

#[tokio::test]
async fn accept_active_escalation_writes_audit_event() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = SignalService::new(&db, EventBus::new(32), Default::default());
    let repo = SignalRepository::new(db.clone());
    let t0 = Utc.with_ymd_and_hms(2026, 6, 15, 10, 0, 0).unwrap();

    let first = svc
        .emit_or_update_at(
            SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::Custom {
                    category: "probe".to_owned(),
                    metadata_json: serde_json::json!({}),
                },
                severity: SignalSeverity::Advisory,
                dedup_key: "active:escalate:audit".to_owned(),
                title: "Latency elevated".to_owned(),
                summary: "Step 1".to_owned(),
                source_ref: SourceRef::None,
                expires_at: None,
                inject_override: None,
            },
            "probe",
            None,
            t0,
        )
        .await
        .unwrap()
        .signal
        .unwrap();

    let escalated = svc
        .emit_or_update_at(
            SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::Custom {
                    category: "probe".to_owned(),
                    metadata_json: serde_json::json!({}),
                },
                severity: SignalSeverity::Urgent,
                dedup_key: "active:escalate:audit".to_owned(),
                title: "Latency critical".to_owned(),
                summary: "Step 2".to_owned(),
                source_ref: SourceRef::None,
                expires_at: None,
                inject_override: None,
            },
            "probe",
            None,
            t0 + Duration::seconds(10),
        )
        .await
        .unwrap()
        .signal
        .unwrap();

    assert_eq!(escalated.escalation_count, 1);
    let events = repo.list_events(first.id).await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].from_state, "active");
    assert_eq!(events[1].to_state, "active");
    assert_eq!(events[1].reason, "escalated severity");
}

#[tokio::test]
async fn accept_snoozed_escalation_wakes_only_on_critical() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = SignalService::new(&db, EventBus::new(32), Default::default());
    let repo = SignalRepository::new(db.clone());
    let t0 = Utc::now();

    let created = svc
        .emit_or_update_at(
            SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::EngineHealth {
                    status: "unknown".to_owned(),
                    latency_ms: None,
                    error_summary: None,
                },
                severity: SignalSeverity::Advisory,
                dedup_key: "snoozed:escalate:wake".to_owned(),
                title: "Health unknown".to_owned(),
                summary: "Initial".to_owned(),
                source_ref: SourceRef::EngineSettings,
                expires_at: None,
                inject_override: None,
            },
            "probe",
            None,
            t0,
        )
        .await
        .unwrap()
        .signal
        .unwrap();

    svc.transition(
        created.id,
        TransitionAction::Snooze {
            until: t0 + Duration::minutes(30),
        },
        "user",
        "snooze 30m",
    )
    .await
    .unwrap();

    // Sub-Critical escalation (Advisory -> Urgent) keeps Snoozed state and suppresses toast.
    let sub_crit = svc
        .emit_or_update_at(
            SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::EngineHealth {
                    status: "unavailable".to_owned(),
                    latency_ms: None,
                    error_summary: None,
                },
                severity: SignalSeverity::Urgent,
                dedup_key: "snoozed:escalate:wake".to_owned(),
                title: "Health unavailable".to_owned(),
                summary: "Escalated to Urgent".to_owned(),
                source_ref: SourceRef::EngineSettings,
                expires_at: None,
                inject_override: None,
            },
            "probe",
            None,
            t0 + Duration::seconds(5),
        )
        .await
        .unwrap();
    assert!(!sub_crit.should_toast);
    let b_sub = sub_crit.signal.unwrap();
    assert!(matches!(b_sub.state, SignalState::Snoozed { .. }));
    assert_eq!(b_sub.severity, SignalSeverity::Urgent);
    assert_eq!(b_sub.escalation_count, 1);

    // Critical escalation wakes Snoozed -> Active and fires toast.
    let crit = svc
        .emit_or_update_at(
            SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::EngineHealth {
                    status: "unreachable".to_owned(),
                    latency_ms: None,
                    error_summary: Some("refused".to_owned()),
                },
                severity: SignalSeverity::Critical,
                dedup_key: "snoozed:escalate:wake".to_owned(),
                title: "Health unreachable".to_owned(),
                summary: "Escalated to Critical".to_owned(),
                source_ref: SourceRef::EngineSettings,
                expires_at: None,
                inject_override: None,
            },
            "probe",
            None,
            t0 + Duration::seconds(10),
        )
        .await
        .unwrap();
    assert!(crit.should_toast);
    let b_crit = crit.signal.unwrap();
    assert_eq!(b_crit.state, SignalState::Active);
    assert_eq!(b_crit.escalation_count, 2);

    let events = repo.list_events(created.id).await.unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(
        (events[2].from_state.as_str(), events[2].to_state.as_str()),
        ("snoozed", "snoozed")
    );
    assert_eq!(
        (events[3].from_state.as_str(), events[3].to_state.as_str()),
        ("snoozed", "active")
    );
}

#[tokio::test]
async fn accept_task_id_reminder_dedup_isolates_same_timestamp_tasks() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = SignalService::new(&db, EventBus::new(32), Default::default());
    let repo = SignalRepository::new(db.clone());
    let remind_at = Utc.with_ymd_and_hms(2026, 6, 15, 16, 0, 0).unwrap();

    let t1 = TaskId::new();
    let t2 = TaskId::new();
    let b1 = handle_domain_event(
        &svc,
        DomainEvent::CalendarReminderDue {
            event_id: None,
            task_id: Some(t1),
            title: "Task One Reminder".to_owned(),
            remind_at,
        },
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .signal
    .unwrap();

    let b2 = handle_domain_event(
        &svc,
        DomainEvent::CalendarReminderDue {
            event_id: None,
            task_id: Some(t2),
            title: "Task Two Reminder".to_owned(),
            remind_at,
        },
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .signal
    .unwrap();

    assert_ne!(b1.id, b2.id);
    assert_ne!(b1.dedup_key, b2.dedup_key);
    assert_eq!(repo.list_open_all().await.unwrap().len(), 2);
}

#[tokio::test]
async fn accept_evaluate_tick_skips_noop_writes_and_refreshes_salience_decay() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = SignalService::new(&db, EventBus::new(32), Default::default());
    let repo = SignalRepository::new(db.clone());
    let t0 = Utc.with_ymd_and_hms(2026, 6, 15, 10, 0, 0).unwrap();

    let b = svc
        .emit_or_update_at(
            SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::Custom {
                    category: "digest".to_owned(),
                    metadata_json: serde_json::json!({}),
                },
                severity: SignalSeverity::Advisory,
                dedup_key: "salience:decay:test".to_owned(),
                title: "Digest".to_owned(),
                summary: "Daily summary".to_owned(),
                source_ref: SourceRef::None,
                expires_at: None,
                inject_override: None,
            },
            "test",
            None,
            t0,
        )
        .await
        .unwrap()
        .signal
        .unwrap();
    let initial_salience = b.salience.value();

    // Steady-state tick 5s later -> zero changes / no-op.
    let noop_tick = svc
        .evaluate_tick(t0 + Duration::seconds(5), None)
        .await
        .unwrap();
    assert_eq!(noop_tick.changed_count, 0);

    // 45m later -> Advisory age decay reduces salience >= 0.01 and refreshes it.
    let decay_tick = svc
        .evaluate_tick(t0 + Duration::minutes(45), None)
        .await
        .unwrap();
    assert_eq!(decay_tick.changed_count, 1);
    let refreshed = repo.get_signal(b.id).await.unwrap().unwrap();
    assert!(refreshed.salience.value() < initial_salience);

    // Invalid RRULE event logs warning and does not abort evaluate_tick.
    let cal_repo = CalendarRepository::new(db);
    cal_repo
        .upsert_event(&CalendarEvent {
            id: EventId::new(),
            title: "Bad RRULE".to_owned(),
            description: String::new(),
            starts_at: t0,
            ends_at: t0 + Duration::minutes(30),
            timezone: "UTC".to_owned(),
            rrule: Some("NOT_A_VALID_RRULE".to_owned()),
            status: EventStatus::Scheduled,
            linked_task_id: None,
            routine_id: None,
            created_at: t0,
            updated_at: t0,
        })
        .await
        .unwrap();
    let resilient = svc
        .evaluate_tick(t0 + Duration::minutes(46), None)
        .await
        .expect("invalid rrule event must not abort evaluate_tick");
    assert_eq!(resilient.changed_count, 0);
}
