//! Pre-fix reproduction tests for ISS-001, ISS-003 (storage), and ISS-009.

use chrono::{Duration as ChronoDuration, Utc};
use companion_core::{
    Beacon, BeaconKind, BeaconScope, BeaconSeverity, BeaconState, CalendarEvent, EventId,
    EventStatus, LibraryFileId, LibraryFileRecord, LibraryFileStatus, MessageId, MessageRecord,
    MessageRole, MessageStatus, ReminderRecord, RoutineId, RoutineRecord, RoutineTargetKind,
    SalienceScore, SourceRef, TaskId, TaskPriority, TaskRecord, TaskStatus, VoiceMetadata,
};
use companion_storage::{
    BeaconRepository, CalendarRepository, ChatRepository, Database, LibraryRepository,
    PersonaRepository, VerifyRepository,
};

fn make_task(id: TaskId, title: &str, parent: Option<TaskId>, deps: Vec<TaskId>) -> TaskRecord {
    let now = Utc::now();
    TaskRecord {
        id,
        title: title.to_owned(),
        description: String::new(),
        priority: TaskPriority::Medium,
        due_at: None,
        status: TaskStatus::Todo,
        parent_task_id: parent,
        dependencies: deps,
        linked_event_id: None,
        routine_id: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn repro_iss001_upsert_task_preserves_reminders_deps_and_subtasks() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarRepository::new(db.clone());
    let now = Utc::now();

    let mut task_b = make_task(TaskId::new(), "Task B", None, vec![]);
    let task_c = make_task(TaskId::new(), "Task C", None, vec![task_b.id]);
    let subtask = make_task(TaskId::new(), "Subtask of B", Some(task_b.id), vec![]);
    cal.upsert_task(&task_b).await.unwrap();
    cal.upsert_task(&task_c).await.unwrap();
    cal.upsert_task(&subtask).await.unwrap();
    cal.upsert_reminder(&ReminderRecord {
        id: "rem-task-b".to_owned(),
        event_id: None,
        task_id: Some(task_b.id),
        remind_at: now - ChronoDuration::minutes(5),
        title: "Remind B".to_owned(),
        fired_at: None,
    })
    .await
    .unwrap();

    task_b.title = "Task B Updated".to_owned();
    cal.upsert_task(&task_b).await.unwrap();

    let due_rems = cal.list_due_reminders(now).await.unwrap();
    assert!(
        due_rems.iter().any(|r| r.id == "rem-task-b"),
        "upsert_task cascade-deleted task reminder"
    );
    let c_deps = cal.list_dependencies(task_c.id).await.unwrap();
    assert_eq!(
        c_deps,
        vec![task_b.id],
        "upsert_task cascade-deleted reverse dependency C->B"
    );
    let sub_loaded = cal.get_task(subtask.id).await.unwrap().unwrap();
    assert_eq!(
        sub_loaded.parent_task_id,
        Some(task_b.id),
        "upsert_task cleared subtask parent_task_id via ON DELETE SET NULL"
    );
}

#[tokio::test]
async fn repro_iss001_upsert_event_preserves_reminders() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarRepository::new(db.clone());
    let now = Utc::now();

    let mut ev = CalendarEvent {
        id: EventId::new(),
        title: "Event E".to_owned(),
        description: String::new(),
        starts_at: now,
        ends_at: now + ChronoDuration::hours(1),
        timezone: "UTC".to_owned(),
        rrule: None,
        status: EventStatus::Scheduled,
        linked_task_id: None,
        routine_id: None,
        created_at: now,
        updated_at: now,
    };
    cal.upsert_event(&ev).await.unwrap();
    cal.upsert_reminder(&ReminderRecord {
        id: "rem-event-e".to_owned(),
        event_id: Some(ev.id),
        task_id: None,
        remind_at: now - ChronoDuration::minutes(5),
        title: "Remind E".to_owned(),
        fired_at: None,
    })
    .await
    .unwrap();
    ev.title = "Event E Updated".to_owned();
    cal.upsert_event(&ev).await.unwrap();
    let due_after_ev = cal.list_due_reminders(now).await.unwrap();
    assert!(
        due_after_ev.iter().any(|r| r.id == "rem-event-e"),
        "upsert_event cascade-deleted event reminder"
    );
}

#[tokio::test]
async fn repro_iss001_upsert_routine_preserves_materializations() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarRepository::new(db.clone());
    let now = Utc::now();

    let mut routine = RoutineRecord {
        id: RoutineId::new(),
        title: "Daily".to_owned(),
        description: String::new(),
        timezone: "UTC".to_owned(),
        starts_at: now,
        rrule: "FREQ=DAILY".to_owned(),
        target_kind: RoutineTargetKind::TaskOnly,
        default_priority: TaskPriority::Medium,
        duration_minutes: 15,
        active: true,
        created_at: now,
        updated_at: now,
    };
    cal.upsert_routine(&routine).await.unwrap();
    assert!(
        cal.materialize_routine_occurrence(routine.id, "2026-05-01T09:00:00Z", None, None, now)
            .await
            .unwrap()
    );
    routine.title = "Daily Updated".to_owned();
    cal.upsert_routine(&routine).await.unwrap();
    let mat_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM routine_materializations WHERE routine_id = ?1")
            .bind(routine.id.to_string())
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        mat_count, 1,
        "upsert_routine cascade-deleted routine_materializations"
    );
}

#[tokio::test]
async fn repro_iss001_upsert_task_rejects_invalid_and_self_dependencies() {
    let db = Database::open_in_memory().await.expect("db");
    let cal = CalendarRepository::new(db.clone());
    let missing_dep = TaskId::new();
    let task_missing = make_task(TaskId::new(), "Dangling Dep", None, vec![missing_dep]);
    assert!(
        cal.upsert_task(&task_missing).await.is_err(),
        "upsert_task must reject non-existent FK dependency"
    );

    let self_id = TaskId::new();
    let task_self = make_task(self_id, "Self Dep", None, vec![self_id]);
    let self_res = cal.upsert_task(&task_self).await;
    assert!(
        self_res.is_err(),
        "upsert_task silently swallowed self-dependency CHECK violation via INSERT OR IGNORE"
    );
}

#[tokio::test]
async fn repro_iss003_insert_message_rejects_cross_persona_conversation() {
    let db = Database::open_in_memory().await.expect("db");
    let chat = ChatRepository::new(db.clone());
    let personas = PersonaRepository::new(db.clone());
    let p_a = chat.ensure_default_persona().await.unwrap();
    let p_b = personas
        .create_persona(
            "Beta".into(),
            "sys".into(),
            None,
            VoiceMetadata::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .unwrap();
    let conv_a = chat
        .create_conversation(p_a, "Persona A Chat")
        .await
        .unwrap();
    let cross_msg = MessageRecord {
        id: MessageId::new(),
        conversation_id: conv_a.id,
        persona_id: p_b.id,
        role: MessageRole::User,
        content: "bleed".to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    };
    let res = chat.insert_message(&cross_msg).await;
    assert!(
        res.is_err(),
        "insert_message allowed Persona B to write into Persona A's conversation"
    );
}

#[tokio::test]
async fn repro_iss009_verify_get_report_handles_empty_json() {
    let db = Database::open_in_memory().await.expect("db");
    let chat = ChatRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.unwrap();
    let conv = chat.create_conversation(pid, "Verify").await.unwrap();
    let msg_id = MessageId::new();
    chat.insert_message(&MessageRecord {
        id: msg_id,
        conversation_id: conv.id,
        persona_id: pid,
        role: MessageRole::Assistant,
        content: "hi".to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    })
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO message_verifications (message_id, questions_json, evidence_json, discrepancies_json, revised, report_json, created_at)
         VALUES (?1, '[]', '[]', '[]', 0, '{}', ?2)",
    )
    .bind(msg_id.to_string())
    .bind(Utc::now().to_rfc3339())
    .execute(db.pool())
    .await
    .unwrap();

    let vrepo = VerifyRepository::new(db.clone());
    let report = vrepo.get_report(msg_id).await;
    assert!(
        matches!(report, Ok(None)),
        "get_report must return Ok(None) for '{{}}' backfill row, got: {report:?}"
    );
}

#[tokio::test]
async fn repro_iss009_library_mark_deferred_preserves_declined() {
    let db = Database::open_in_memory().await.expect("db");
    let lrepo = LibraryRepository::new(db.clone());
    let now = Utc::now();
    let file_id = LibraryFileId::new();
    lrepo
        .upsert_file(&LibraryFileRecord {
            id: file_id,
            rel_path: "secret.md".to_owned(),
            size_bytes: 10,
            mtime_ns: 1,
            content_hash: None,
            extension: "md".to_owned(),
            status: LibraryFileStatus::New,
            deferred_until: None,
            declined_at: None,
            chunk_count: 0,
            last_error: None,
            updated_at: now,
        })
        .await
        .unwrap();
    lrepo.mark_declined(file_id, now).await.unwrap();
    let defer_res = lrepo
        .mark_deferred(file_id, now + ChronoDuration::hours(24), now)
        .await;
    let rec = lrepo.get_by_id(file_id).await.unwrap().unwrap();
    assert!(
        defer_res.is_err() && rec.status == LibraryFileStatus::Declined,
        "mark_deferred must not overwrite a permanently declined file (status={:?}, res={defer_res:?})",
        rec.status
    );
}

#[tokio::test]
async fn accept_iss001_003_005_009_repository_edge_cases() {
    let db = Database::open_in_memory().await.expect("db");
    let now = Utc::now();

    // ISS-001: delete_event / delete_task clear counterpart linked_task_id / linked_event_id
    let cal = CalendarRepository::new(db.clone());
    let mut ev = CalendarEvent {
        id: EventId::new(),
        title: "Linked E".to_owned(),
        description: String::new(),
        starts_at: now,
        ends_at: now + ChronoDuration::hours(1),
        timezone: "UTC".to_owned(),
        rrule: None,
        status: EventStatus::Scheduled,
        linked_task_id: None,
        routine_id: None,
        created_at: now,
        updated_at: now,
    };
    let mut tk = make_task(TaskId::new(), "Linked T", None, vec![]);
    ev.linked_task_id = Some(tk.id);
    tk.linked_event_id = Some(ev.id);
    cal.upsert_event(&ev).await.unwrap();
    cal.upsert_task(&tk).await.unwrap();
    cal.delete_event(ev.id).await.unwrap();
    assert_eq!(
        cal.get_task(tk.id).await.unwrap().unwrap().linked_event_id,
        None
    );
    cal.upsert_event(&ev).await.unwrap();
    cal.delete_task(tk.id).await.unwrap();
    assert_eq!(
        cal.get_event(ev.id).await.unwrap().unwrap().linked_task_id,
        None
    );

    // ISS-003: update_message_completion rejects wrong conversation_id
    let chat = ChatRepository::new(db.clone());
    let p_a = chat.ensure_default_persona().await.unwrap();
    let conv1 = chat.create_conversation(p_a, "C1").await.unwrap();
    let conv2 = chat.create_conversation(p_a, "C2").await.unwrap();
    let msg_id = MessageId::new();
    chat.insert_message(&MessageRecord {
        id: msg_id,
        conversation_id: conv1.id,
        persona_id: p_a,
        role: MessageRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        status: MessageStatus::Streaming,
        token_count: None,
        created_at: now,
    })
    .await
    .unwrap();
    assert!(
        chat.update_message_completion(
            msg_id,
            conv2.id,
            "hijack",
            None,
            MessageStatus::Completed,
            None
        )
        .await
        .is_err()
    );

    // ISS-005: 2-persona concurrent delete_persona race + cursor/beacon cleanup
    let personas = PersonaRepository::new(db.clone());
    let p_b = personas
        .create_persona(
            "B".into(),
            "sys".into(),
            None,
            VoiceMetadata::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .unwrap();
    chat.set_app_state(
        &format!("persona_cursor_{}", p_b.id),
        &format!("\"{}\"", conv1.id),
    )
    .await
    .unwrap();
    let beacons = BeaconRepository::new(db.clone());
    beacons
        .insert_beacon_tx(
            &Beacon {
                id: companion_core::BeaconId::new(),
                scope: BeaconScope::Persona(p_b.id),
                kind: BeaconKind::EmotionShift {
                    persona_id: p_b.id,
                    dominant_emotion: "Joy".into(),
                    delta_magnitude: 0.2,
                },
                severity: BeaconSeverity::Advisory,
                state: BeaconState::Active,
                salience: SalienceScore::new(0.5),
                dedup_key: format!("persona:{}:test", p_b.id),
                title: "T".into(),
                summary: "S".into(),
                source_ref: SourceRef::EmotionInspector(p_b.id),
                created_at: now,
                updated_at: now,
                expires_at: None,
                escalation_count: 0,
                inject_into_context: false,
            },
            "test",
            "seed",
        )
        .await
        .unwrap();
    let (r1, r2) = tokio::join!(
        personas.delete_persona(p_a),
        personas.delete_persona(p_b.id)
    );
    assert_eq!(usize::from(r1.is_ok()) + usize::from(r2.is_ok()), 1);
    assert_eq!(personas.list_personas().await.unwrap().len(), 1);
    if r2.is_ok() {
        assert!(
            chat.get_app_state(&format!("persona_cursor_{}", p_b.id))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            beacons
                .list_for_scope(Some(p_b.id), true)
                .await
                .unwrap()
                .is_empty()
        );
    }

    // ISS-009: upsert_file_canonical returns existing ID on declined rel_path conflict
    let lrepo = LibraryRepository::new(db.clone());
    let orig_id = LibraryFileId::new();
    let mut rec = LibraryFileRecord {
        id: orig_id,
        rel_path: "canon.md".into(),
        size_bytes: 5,
        mtime_ns: 1,
        content_hash: None,
        extension: "md".into(),
        status: LibraryFileStatus::New,
        deferred_until: None,
        declined_at: None,
        chunk_count: 0,
        last_error: None,
        updated_at: now,
    };
    assert_eq!(lrepo.upsert_file_canonical(&rec).await.unwrap(), orig_id);
    lrepo.mark_declined(orig_id, now).await.unwrap();
    rec.id = LibraryFileId::new();
    assert_eq!(lrepo.upsert_file_canonical(&rec).await.unwrap(), orig_id);
}
