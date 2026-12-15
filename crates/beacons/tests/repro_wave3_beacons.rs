//! Pre-fix reproduction tests for Wave 3 `ISS-021` & `ISS-022` (Beacons evaluator, isolation, lifecycle, storage).

use chrono::{Duration, TimeZone, Utc};
use companion_beacons::{BeaconDraft, BeaconService, TransitionAction, handle_domain_event};
use companion_core::{
    BeaconKind, BeaconScope, BeaconSeverity, BeaconState, CalendarEvent, DomainEvent,
    EngineHealthState, EventBus, EventId, EventStatus, MessageId, PersonaId, QuietHoursConfig,
    SourceRef, TaskId, TaskPriority, TaskRecord, TaskStatus,
};
use companion_storage::{BeaconRepository, CalendarRepository, Database};

fn make_task(
    id: TaskId,
    title: &str,
    priority: TaskPriority,
    due_at: chrono::DateTime<Utc>,
) -> TaskRecord {
    let now = Utc::now();
    TaskRecord {
        id,
        title: title.to_owned(),
        description: String::new(),
        priority,
        due_at: Some(due_at),
        status: TaskStatus::Todo,
        parent_task_id: None,
        dependencies: Vec::new(),
        linked_event_id: None,
        routine_id: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn repro_iss021_evaluate_tick_reports_changed_count_for_advisory_event_and_actionable_task() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let cal_repo = CalendarRepository::new(db.clone());
    let now = Utc.with_ymd_and_hms(2026, 6, 15, 10, 0, 0).unwrap();

    // 1. Upcoming event in 20m -> Advisory (should_toast = false)
    let ev = CalendarEvent {
        id: EventId::new(),
        title: "Design Review".to_owned(),
        description: String::new(),
        starts_at: now + Duration::minutes(20),
        ends_at: now + Duration::minutes(80),
        timezone: "UTC".to_owned(),
        rrule: None,
        status: EventStatus::Scheduled,
        linked_task_id: None,
        routine_id: None,
        created_at: now,
        updated_at: now,
    };
    cal_repo.upsert_event(&ev).await.expect("upsert event");

    // 2. Overdue task -> Actionable (should_toast = false)
    let t = make_task(
        TaskId::new(),
        "Submit Report",
        TaskPriority::Medium,
        now - Duration::minutes(30),
    );
    cal_repo.upsert_task(&t).await.expect("upsert task");

    let summary = svc.evaluate_tick(now, None).await.expect("evaluate_tick");
    assert_eq!(
        summary.changed_count, 2,
        "new Advisory event + Actionable task beacons must increment changed_count so UI refreshes"
    );
}

#[tokio::test]
async fn repro_iss021_same_dedup_key_across_personas_must_not_collide() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let persona_a = PersonaId::new();
    let persona_b = PersonaId::new();

    let out_a = svc
        .emit_or_update(
            BeaconDraft {
                scope: BeaconScope::Persona(persona_a),
                kind: BeaconKind::Custom {
                    category: "digest".to_owned(),
                    metadata_json: serde_json::json!({ "owner": "A" }),
                },
                severity: BeaconSeverity::Actionable,
                dedup_key: "shared:digest:key".to_owned(),
                title: "Persona A Digest".to_owned(),
                summary: "Private to A".to_owned(),
                source_ref: SourceRef::EmotionInspector(persona_a),
                expires_at: None,
                inject_override: None,
            },
            "test",
            None,
        )
        .await
        .expect("emit A")
        .beacon
        .expect("beacon A");

    let out_b = svc
        .emit_or_update(
            BeaconDraft {
                scope: BeaconScope::Persona(persona_b),
                kind: BeaconKind::Custom {
                    category: "digest".to_owned(),
                    metadata_json: serde_json::json!({ "owner": "B" }),
                },
                severity: BeaconSeverity::Actionable,
                dedup_key: "shared:digest:key".to_owned(),
                title: "Persona B Digest".to_owned(),
                summary: "Private to B".to_owned(),
                source_ref: SourceRef::EmotionInspector(persona_b),
                expires_at: None,
                inject_override: None,
            },
            "test",
            None,
        )
        .await
        .expect("emit B")
        .beacon
        .expect("beacon B");

    assert_ne!(
        out_a.id, out_b.id,
        "same dedup_key under distinct personas must create isolated beacons, not collide"
    );
    let a_list = svc.list_for_persona(persona_a, false).await.unwrap();
    assert!(
        a_list.iter().any(|b| b.title == "Persona A Digest"),
        "Persona A's beacon must not be overwritten by Persona B"
    );
}

#[tokio::test]
async fn repro_iss021_task_cooldown_does_not_bleed_and_dismissed_task_does_not_respawn() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let cal_repo = CalendarRepository::new(db.clone());
    let repo = BeaconRepository::new(db.clone());
    let t0 = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();

    // Task 1 overdue by 25h (Urgent)
    let task1_id = TaskId::new();
    let task1 = make_task(
        task1_id,
        "Urgent Task 1",
        TaskPriority::High,
        t0 - Duration::hours(25),
    );
    cal_repo.upsert_task(&task1).await.unwrap();
    let _ = svc.evaluate_tick(t0, None).await.unwrap();

    let b1 = repo
        .find_open_by_dedup_key(&format!("task:overdue:{task1_id}"))
        .await
        .unwrap()
        .expect("task1 beacon created");
    svc.transition(b1.id, TransitionAction::Dismiss, "user", "dismissed")
        .await
        .expect("dismiss task1");

    // Task 2 becomes overdue 10s later -> must NOT be blocked by Task 1's 30m cooldown.
    let task2_id = TaskId::new();
    let task2 = make_task(
        task2_id,
        "Task 2",
        TaskPriority::Medium,
        t0 - Duration::minutes(5),
    );
    cal_repo.upsert_task(&task2).await.unwrap();
    let _ = svc
        .evaluate_tick(t0 + Duration::seconds(10), None)
        .await
        .unwrap();
    assert!(
        repo.find_open_by_dedup_key(&format!("task:overdue:{task2_id}"))
            .await
            .unwrap()
            .is_some(),
        "dismissing Task 1 must not suppress Task 2's overdue beacon"
    );

    // 35m later (past 30m cooldown), dismissed Urgent Task 1 must NOT respawn.
    let after_cooldown = t0 + Duration::minutes(35);
    let _ = svc.evaluate_tick(after_cooldown, None).await.unwrap();
    assert!(
        repo.find_open_by_dedup_key(&format!("task:overdue:{task1_id}"))
            .await
            .unwrap()
            .is_none(),
        "explicitly dismissed overdue task beacon must not respawn after cooldown expiry"
    );
}

#[tokio::test]
async fn repro_iss021_recurring_event_second_occurrence_triggers_calendar_upcoming() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let cal_repo = CalendarRepository::new(db.clone());
    let repo = BeaconRepository::new(db.clone());

    let occ1 = Utc.with_ymd_and_hms(2026, 6, 15, 9, 0, 0).unwrap();
    let ev = CalendarEvent {
        id: EventId::new(),
        title: "Daily Standup".to_owned(),
        description: String::new(),
        starts_at: occ1,
        ends_at: occ1 + Duration::minutes(30),
        timezone: "UTC".to_owned(),
        rrule: Some("FREQ=DAILY;COUNT=3".to_owned()),
        status: EventStatus::Scheduled,
        linked_task_id: None,
        routine_id: None,
        created_at: occ1,
        updated_at: occ1,
    };
    cal_repo.upsert_event(&ev).await.unwrap();

    // Evaluate 5 minutes before occurrence #2 (2026-06-16 08:55 UTC).
    let before_occ2 = occ1 + Duration::days(1) - Duration::minutes(5);
    let _ = svc.evaluate_tick(before_occ2, None).await.unwrap();
    let open = repo.list_open_all().await.unwrap();
    assert!(
        open.iter().any(
            |b| matches!(b.kind, BeaconKind::CalendarUpcoming { event_id, .. } if event_id == ev.id)
        ),
        "recurring event occurrence #2 must trigger CalendarUpcoming beacon"
    );
}

#[tokio::test]
async fn repro_iss021_runtime_auto_resolves_done_task_and_healthy_engine() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let cal_repo = CalendarRepository::new(db.clone());
    let repo = BeaconRepository::new(db.clone());
    let now = Utc.with_ymd_and_hms(2026, 6, 15, 14, 0, 0).unwrap();

    // Part A: overdue task marked Done -> evaluate_tick resolves beacon at runtime
    let tid = TaskId::new();
    let mut task = make_task(
        tid,
        "Finish Docs",
        TaskPriority::High,
        now - Duration::hours(1),
    );
    cal_repo.upsert_task(&task).await.unwrap();
    let _ = svc.evaluate_tick(now, None).await.unwrap();
    assert!(
        repo.find_open_by_dedup_key(&format!("task:overdue:{tid}"))
            .await
            .unwrap()
            .is_some()
    );
    task.status = TaskStatus::Done;
    task.completed_at = Some(now);
    cal_repo.upsert_task(&task).await.unwrap();
    let _ = svc
        .evaluate_tick(now + Duration::seconds(5), None)
        .await
        .unwrap();
    assert!(
        repo.find_open_by_dedup_key(&format!("task:overdue:{tid}"))
            .await
            .unwrap()
            .is_none(),
        "evaluate_tick must auto-resolve TaskOverdue beacon once task is Done"
    );

    // Part B: engine Unreachable -> Healthy resolves engine:health:status beacon
    let _ = handle_domain_event(
        &svc,
        DomainEvent::EngineHealthChanged {
            state: EngineHealthState::Unreachable,
            latency_ms: None,
            error_summary: Some("refused".to_owned()),
            observed_at: now,
        },
        None,
    )
    .await
    .unwrap();
    assert!(
        repo.find_open_by_dedup_key("engine:health:status")
            .await
            .unwrap()
            .is_some()
    );
    let _ = handle_domain_event(
        &svc,
        DomainEvent::EngineHealthChanged {
            state: EngineHealthState::Healthy,
            latency_ms: Some(12),
            error_summary: None,
            observed_at: now + Duration::seconds(10),
        },
        None,
    )
    .await
    .unwrap();
    assert!(
        repo.find_open_by_dedup_key("engine:health:status")
            .await
            .unwrap()
            .is_none(),
        "EngineHealthChanged(Healthy) must auto-resolve open engine:health:status beacon"
    );
}

#[tokio::test]
async fn repro_iss021_expired_snoozed_beacon_expires_without_stale_toast() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let repo = BeaconRepository::new(db.clone());
    let now = Utc::now();

    let created = svc
        .emit_or_update(
            BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::Custom {
                    category: "alert".to_owned(),
                    metadata_json: serde_json::json!({}),
                },
                severity: BeaconSeverity::Urgent,
                dedup_key: "snooze:expiry:test".to_owned(),
                title: "Expiring Urgent".to_owned(),
                summary: "Expires soon".to_owned(),
                source_ref: SourceRef::None,
                expires_at: Some(now + Duration::minutes(5)),
                inject_override: None,
            },
            "test",
            None,
        )
        .await
        .unwrap()
        .beacon
        .unwrap();

    svc.transition(
        created.id,
        TransitionAction::Snooze {
            until: now + Duration::minutes(10),
        },
        "user",
        "snooze past ttl",
    )
    .await
    .expect("snooze");

    // Tick after BOTH expires_at (+5m) and snooze until (+10m) have elapsed.
    let tick = svc
        .evaluate_tick(now + Duration::minutes(15), None)
        .await
        .expect("evaluate_tick");
    assert!(
        tick.toast_candidates.is_empty(),
        "expired snoozed beacon must NOT fire a stale Urgent toast"
    );
    let reloaded = repo.get_beacon(created.id).await.unwrap().unwrap();
    assert!(
        matches!(reloaded.state, BeaconState::Expired { .. }),
        "expired snoozed beacon must transition directly to Expired, got {:?}",
        reloaded.state
    );
}

#[tokio::test]
async fn repro_iss022_escalating_acknowledged_beacon_persists_updated_kind_json() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let repo = BeaconRepository::new(db.clone());
    let msg_id = MessageId::new();

    let initial = svc
        .emit_or_update(
            BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::VerificationDiscrepancy {
                    message_id: msg_id,
                    discrepancy_count: 1,
                },
                severity: BeaconSeverity::Advisory,
                dedup_key: format!("verify:discrepancy:{msg_id}"),
                title: "1 discrepancy".to_owned(),
                summary: "Initial".to_owned(),
                source_ref: SourceRef::None,
                expires_at: None,
                inject_override: None,
            },
            "test",
            None,
        )
        .await
        .unwrap()
        .beacon
        .unwrap();

    svc.transition(initial.id, TransitionAction::Acknowledge, "user", "ack")
        .await
        .unwrap();

    let _escalated = svc
        .emit_or_update(
            BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::VerificationDiscrepancy {
                    message_id: msg_id,
                    discrepancy_count: 4,
                },
                severity: BeaconSeverity::Urgent,
                dedup_key: format!("verify:discrepancy:{msg_id}"),
                title: "4 discrepancies".to_owned(),
                summary: "Escalated".to_owned(),
                source_ref: SourceRef::None,
                expires_at: None,
                inject_override: None,
            },
            "test",
            None,
        )
        .await
        .unwrap()
        .beacon
        .unwrap();

    let reloaded = repo.get_beacon(initial.id).await.unwrap().unwrap();
    assert_eq!(
        reloaded.kind,
        BeaconKind::VerificationDiscrepancy {
            message_id: msg_id,
            discrepancy_count: 4
        },
        "transition_beacon_tx must persist updated kind_json when escalating Acknowledged beacon"
    );
}

#[tokio::test]
async fn repro_iss022_malformed_scope_key_fails_closed_and_none_scope_excludes_persona_beacons() {
    let db = Database::open_in_memory().await.expect("db");
    let svc = BeaconService::new(&db, EventBus::new(32), QuietHoursConfig::default());
    let repo = BeaconRepository::new(db.clone());
    let persona_a = PersonaId::new();

    // Part A: list_for_scope(None, ...) must only return Global beacons, never Persona(A).
    let _priv = svc
        .create_custom(
            BeaconScope::Persona(persona_a),
            "Secret A".to_owned(),
            "Confidential".to_owned(),
            BeaconSeverity::Actionable,
            Some(60),
            "test",
        )
        .await
        .unwrap();

    let global_only = repo.list_for_scope(None, false).await.unwrap();
    assert!(
        !global_only
            .iter()
            .any(|b| b.scope == BeaconScope::Persona(persona_a)),
        "list_for_scope(None, ...) must NOT leak persona-private beacons"
    );

    // Part B: malformed scope_key 'persona:not-a-uuid' must fail closed (None), never Global.
    assert_eq!(
        BeaconScope::from_scope_key("persona:not-a-uuid"),
        None,
        "malformed scope_key 'persona:not-a-uuid' must never fail open to Global"
    );
}
