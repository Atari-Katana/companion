//! Exhaustive unit and SQLite integration tests for `crates/beacons` (§4.14).

use chrono::{Duration, NaiveTime, Utc};
use companion_beacons::{
    BeaconDraft, BeaconError, BeaconService, SalienceInput, TransitionAction, compute_salience,
    handle_domain_event, validate_and_apply_transition,
};
use companion_core::{
    Beacon, BeaconId, BeaconKind, BeaconRule, BeaconScope, BeaconSeverity, BeaconState,
    CalendarEvent, DomainEvent, EngineHealthState, EventBus, EventId, PersonaId, QuietHoursConfig,
    SalienceScore, SourceRef, TaskId, TaskPriority, TaskRecord, TaskStatus,
};
use companion_storage::{BeaconRepository, CalendarRepository, Database};

fn sample_beacon(scope: BeaconScope, severity: BeaconSeverity) -> Beacon {
    let now = Utc::now();
    Beacon {
        id: BeaconId::new(),
        scope,
        kind: BeaconKind::Custom {
            category: "test".to_owned(),
            metadata_json: serde_json::json!({}),
        },
        severity,
        state: BeaconState::Active,
        salience: SalienceScore::new(0.5),
        dedup_key: format!("test:{}", uuid::Uuid::now_v7()),
        title: "Sample".to_owned(),
        summary: "Summary".to_owned(),
        source_ref: SourceRef::None,
        created_at: now,
        updated_at: now,
        expires_at: None,
        escalation_count: 0,
        inject_into_context: true,
    }
}

#[test]
fn state_machine_enforces_terminal_immutability_and_escalation_rule() {
    let now = Utc::now();
    let mut b = sample_beacon(BeaconScope::Global, BeaconSeverity::Advisory);

    let (from, to) =
        validate_and_apply_transition(&mut b, TransitionAction::Acknowledge, now).expect("ack");
    assert_eq!((from, to), ("active", "acknowledged"));

    // Escalation at equal severity must fail
    let err = validate_and_apply_transition(
        &mut b,
        TransitionAction::Escalate {
            new_severity: BeaconSeverity::Advisory,
        },
        now,
    )
    .expect_err("equal severity cannot reopen acknowledged");
    assert!(matches!(err, BeaconError::InvalidTransition { .. }));

    // Escalation at strictly higher severity reopens to Active
    let (from, to) = validate_and_apply_transition(
        &mut b,
        TransitionAction::Escalate {
            new_severity: BeaconSeverity::Urgent,
        },
        now,
    )
    .expect("escalate");
    assert_eq!((from, to), ("acknowledged", "active"));
    assert_eq!(b.escalation_count, 1);

    // Snooze & early wake rejection
    validate_and_apply_transition(
        &mut b,
        TransitionAction::Snooze {
            until: now + Duration::minutes(10),
        },
        now,
    )
    .expect("snooze");
    assert!(
        validate_and_apply_transition(
            &mut b,
            TransitionAction::WakeFromSnooze,
            now + Duration::minutes(5)
        )
        .is_err()
    );
    validate_and_apply_transition(
        &mut b,
        TransitionAction::WakeFromSnooze,
        now + Duration::minutes(11),
    )
    .expect("wake once elapsed");

    // Resolve -> terminal
    validate_and_apply_transition(
        &mut b,
        TransitionAction::Resolve {
            note: Some("done".to_owned()),
        },
        now + Duration::minutes(12),
    )
    .expect("resolve");
    assert!(b.state.is_terminal());
    assert!(validate_and_apply_transition(&mut b, TransitionAction::Dismiss, now).is_err());
}

#[test]
fn salience_math_respects_deadlines_decay_affinity_and_critical_floor() {
    let now = Utc::now();
    let pid = PersonaId::new();
    let kind_deadline = BeaconKind::CalendarUpcoming {
        event_id: EventId::new(),
        starts_at: now + Duration::minutes(5),
    };
    let urgent_near = compute_salience(&SalienceInput {
        scope: BeaconScope::Persona(pid),
        kind: &kind_deadline,
        severity: BeaconSeverity::Urgent,
        created_at: now,
        now,
        dismiss_ratio: 0.0,
        persona_pad: Some((0.9, -0.8)),
    });
    let urgent_same_global = compute_salience(&SalienceInput {
        scope: BeaconScope::Global,
        kind: &kind_deadline,
        severity: BeaconSeverity::Urgent,
        created_at: now,
        now,
        dismiss_ratio: 0.0,
        persona_pad: None,
    });
    assert!(
        (urgent_near.value() - urgent_same_global.value()).abs() < f32::EPSILON,
        "Urgent must ignore persona mood modulation"
    );

    let crit_high_dismiss = compute_salience(&SalienceInput {
        scope: BeaconScope::Global,
        kind: &BeaconKind::EngineHealth {
            status: "unreachable".to_owned(),
            latency_ms: None,
            error_summary: None,
        },
        severity: BeaconSeverity::Critical,
        created_at: now,
        now,
        dismiss_ratio: 1.0,
        persona_pad: None,
    });
    assert!(crit_high_dismiss.value() >= 0.95);

    let ambient_stale = compute_salience(&SalienceInput {
        scope: BeaconScope::Persona(pid),
        kind: &BeaconKind::EmotionShift {
            persona_id: pid,
            dominant_emotion: "Calm".to_owned(),
            delta_magnitude: 0.3,
        },
        severity: BeaconSeverity::Ambient,
        created_at: now - Duration::hours(3),
        now,
        dismiss_ratio: 0.8,
        persona_pad: Some((-0.2, 0.4)),
    });
    assert!(ambient_stale.value() >= 0.05 && ambient_stale.value() < 0.15);
}

#[tokio::test]
async fn dedup_cooldown_quiet_hours_persona_isolation_and_reconcile_work() {
    let db = Database::open_in_memory().await.expect("mem db");
    let bus = EventBus::new(64);
    let qcfg = QuietHoursConfig {
        enabled: true,
        start_hour: 22,
        start_minute: 0,
        end_hour: 7,
        end_minute: 0,
        focus_mode: false,
        ..QuietHoursConfig::default()
    };
    let svc = BeaconService::new(&db, bus, qcfg);
    let repo = BeaconRepository::new(db.clone());
    let cal_repo = CalendarRepository::new(db.clone());

    // Quiet hours override semantics
    let night = NaiveTime::from_hms_opt(23, 45, 0).expect("time");
    let day = NaiveTime::from_hms_opt(12, 0, 0).expect("time");
    let no_bypass = BeaconRule {
        quiet_hours_bypass: false,
        ..BeaconRule::default_for_kind("custom")
    };
    assert!(svc.is_suppressed_at(BeaconSeverity::Urgent, &no_bypass, night));
    assert!(!svc.is_suppressed_at(BeaconSeverity::Urgent, &no_bypass, day));
    assert!(!svc.is_suppressed_at(BeaconSeverity::Critical, &no_bypass, night));

    // Event deduplication + atomic audit log
    let persona_a = PersonaId::new();
    let persona_b = PersonaId::new();
    let first = handle_domain_event(
        &svc,
        DomainEvent::EmotionUpdated {
            persona_id: persona_a,
            dominant_emotion: "Excited".to_owned(),
            delta_magnitude: 0.45,
        },
        None,
    )
    .await
    .expect("emit")
    .expect("created");
    let b1 = first.beacon.expect("beacon");
    let second = handle_domain_event(
        &svc,
        DomainEvent::EmotionUpdated {
            persona_id: persona_a,
            dominant_emotion: "Joyful".to_owned(),
            delta_magnitude: 0.65,
        },
        None,
    )
    .await
    .expect("dedup update")
    .expect("updated");
    assert_eq!(second.beacon.expect("beacon").id, b1.id);

    // Custom beacon in Persona A scope must NEVER appear in Persona B prompt context
    let custom_out = svc
        .create_custom(
            BeaconScope::Persona(persona_a),
            "Persona A Secret Deadline".to_owned(),
            "Review internal A draft.".to_owned(),
            BeaconSeverity::Actionable,
            Some(60),
            "agent:test",
        )
        .await
        .expect("custom")
        .beacon
        .expect("custom beacon");
    let ctx_a = svc
        .format_context_block(persona_a, 400)
        .await
        .expect("ctx a");
    let ctx_b = svc
        .format_context_block(persona_b, 400)
        .await
        .expect("ctx b");
    assert!(ctx_a.contains("Persona A Secret Deadline"));
    assert!(!ctx_b.contains("Persona A Secret Deadline"));

    // Cooldown suppression after terminal Dismiss on non-Critical kind
    svc.transition(custom_out.id, TransitionAction::Dismiss, "user", "done")
        .await
        .expect("dismiss");
    let events = repo.list_events(custom_out.id).await.expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].to_state, "dismissed");

    let suppressed = svc
        .emit_or_update(
            BeaconDraft {
                scope: BeaconScope::Persona(persona_a),
                kind: BeaconKind::Custom {
                    category: "repeat".to_owned(),
                    metadata_json: serde_json::json!({}),
                },
                severity: BeaconSeverity::Advisory,
                dedup_key: "custom:cooldown_check".to_owned(),
                title: "Suppressed by cooldown".to_owned(),
                summary: "Should be skipped".to_owned(),
                source_ref: SourceRef::None,
                expires_at: None,
                inject_override: None,
            },
            "system",
            None,
        )
        .await
        .expect("cooldown check");
    assert!(suppressed.beacon.is_none());

    // Startup reconciliation auto-resolves TaskOverdue when task transitions to Done
    let now = Utc::now();
    let task_id = TaskId::new();
    let mut task = TaskRecord {
        id: task_id,
        title: "Overdue Task".to_owned(),
        description: String::new(),
        priority: TaskPriority::High,
        due_at: Some(now - Duration::hours(2)),
        status: TaskStatus::Todo,
        parent_task_id: None,
        dependencies: Vec::new(),
        linked_event_id: None,
        routine_id: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    };
    cal_repo.upsert_task(&task).await.expect("upsert task");
    let _tick = svc.evaluate_tick(now, None).await.expect("eval tick");
    let open_before = repo.list_open_all().await.expect("open before");
    assert!(
        open_before.iter().any(
            |b| matches!(b.kind, BeaconKind::TaskOverdue { task_id: id, .. } if id == task_id)
        )
    );

    task.status = TaskStatus::Done;
    task.completed_at = Some(now);
    cal_repo.upsert_task(&task).await.expect("mark done");
    let reconciled = svc.reconcile_startup(now).await.expect("reconcile");
    assert!(reconciled >= 1);
    let open_after = repo.list_open_all().await.expect("open after");
    assert!(
        !open_after.iter().any(
            |b| matches!(b.kind, BeaconKind::TaskOverdue { task_id: id, .. } if id == task_id)
        )
    );

    // EngineHealth critical fires toast even during quiet hours
    let eng = handle_domain_event(
        &svc,
        DomainEvent::EngineHealthChanged {
            state: EngineHealthState::Unreachable,
            latency_ms: None,
            error_summary: Some("connection refused".to_owned()),
            observed_at: now,
        },
        None,
    )
    .await
    .expect("engine health")
    .expect("created");
    assert!(eng.should_toast);

    // Unused CalendarEvent symbol sanity check
    let _ev_type_check: Option<CalendarEvent> = None;
}
