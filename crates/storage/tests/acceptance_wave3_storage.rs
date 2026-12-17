//! Wave 3 Stage B acceptance tests for `crates/storage` (`ISS-022`).

use chrono::{Duration, Utc};
use companion_core::{
    CalendarEvent, EventId, EventStatus, PersonaId, SalienceScore, Signal, SignalId, SignalKind,
    SignalScope, SignalSeverity, SignalState, SourceRef, TaskId, TaskPriority, TaskRecord,
    TaskStatus,
};
use companion_storage::{CalendarRepository, Database, SignalRepository, StorageError};
use sqlx::Row;
use sqlx::sqlite::SqliteConnectOptions;

#[tokio::test]
async fn accept_malformed_scope_key_returns_corrupt_data() {
    let db = Database::open_in_memory().await.expect("db");
    let repo = SignalRepository::new(db.clone());
    let bad_id = uuid::Uuid::now_v7().to_string();
    let now_str = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO signals (
            id, scope_key, kind_key, kind_json, severity, state_kind, state_json, salience,
            dedup_key, title, summary, source_ref_json, created_at, updated_at, expires_at,
            escalation_count, inject_into_context
        ) VALUES (?1, 'persona:not-a-uuid', 'custom',
            '{\"kind\":\"custom\",\"category\":\"x\",\"metadata_json\":{}}',
            1, 'active', '{\"state\":\"active\"}', 0.5, 'bad:scope', 'Bad', 'Bad',
            '{\"target\":\"none\"}', ?2, ?2, NULL, 0, 1)",
    )
    .bind(&bad_id)
    .bind(&now_str)
    .execute(db.pool())
    .await
    .expect("seed malformed row");

    let err = repo
        .list_open_all()
        .await
        .expect_err("malformed scope_key must fail closed");
    assert!(
        matches!(
            err,
            StorageError::CorruptData {
                field: "signals.scope_key",
                ..
            }
        ),
        "expected CorruptData for signals.scope_key, got: {err:?}"
    );
}

#[tokio::test]
async fn accept_migration_005_to_006_upgrade_partitions_open_dedup_by_scope() {
    let tmp = tempfile::tempdir().expect("tmp");
    let db_path = tmp.path().join("upgrade_005_to_006.db");

    // Step 1: Manually initialize DB at schema version 5 (001..005) without 006.
    {
        let opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = sqlx::SqlitePool::connect_with(opts).await.expect("connect");
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );",
        )
        .execute(&pool)
        .await
        .unwrap();

        let pre_migrations = [
            (
                1_i64,
                "001_foundation",
                include_str!("../migrations/001_foundation.sql"),
            ),
            (
                2,
                "002_phase2_personas_and_vectors",
                include_str!("../migrations/002_phase2_personas_and_vectors.sql"),
            ),
            (
                3,
                "003_phase3_library_and_verify",
                include_str!("../migrations/003_phase3_library_and_verify.sql"),
            ),
            (
                4,
                "004_phase4_calendar",
                include_str!("../migrations/004_phase4_calendar.sql"),
            ),
            (
                5,
                "005_phase6_beacons",
                include_str!("../migrations/005_phase6_beacons.sql"),
            ),
        ];
        for (ver, name, sql) in pre_migrations {
            sqlx::raw_sql(sql)
                .execute(&pool)
                .await
                .expect("apply pre migration");
            sqlx::query(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            )
            .bind(ver)
            .bind(name)
            .bind(Utc::now().to_rfc3339())
            .execute(&pool)
            .await
            .unwrap();
        }
        pool.close().await;
    }

    // Step 2: Re-open via Database::open -> applies migration 006 automatically.
    let db = Database::open(&db_path, 5000).await.expect("upgrade open");
    let max_ver: i64 = sqlx::query("SELECT MAX(version) AS v FROM schema_migrations")
        .fetch_one(db.pool())
        .await
        .unwrap()
        .try_get("v")
        .unwrap();
    assert_eq!(max_ver, 7, "migrations 006..007 must be applied on upgrade");

    // Step 3: Insert open signals with identical dedup_key under Persona A and Persona B.
    let repo = SignalRepository::new(db.clone());
    let now = Utc::now();
    let pa = PersonaId::new();
    let pb = PersonaId::new();
    for (scope, title) in [
        (SignalScope::Persona(pa), "A"),
        (SignalScope::Persona(pb), "B"),
    ] {
        let b = Signal {
            id: SignalId::new(),
            scope,
            kind: SignalKind::Custom {
                category: "upgrade".to_owned(),
                metadata_json: serde_json::json!({}),
            },
            severity: SignalSeverity::Advisory,
            state: SignalState::Active,
            salience: SalienceScore::new(0.4),
            dedup_key: "shared:upgrade:key".to_owned(),
            title: title.to_owned(),
            summary: title.to_owned(),
            source_ref: SourceRef::None,
            created_at: now,
            updated_at: now,
            expires_at: None,
            escalation_count: 0,
            inject_into_context: true,
        };
        repo.insert_signal_tx(&b, "test", "seed").await.unwrap();
    }

    assert!(
        repo.find_open_by_scope_and_dedup_key(SignalScope::Persona(pa), "shared:upgrade:key")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        repo.find_open_by_scope_and_dedup_key(SignalScope::Persona(pb), "shared:upgrade:key")
            .await
            .unwrap()
            .is_some()
    );
    db.close().await;
}

#[tokio::test]
async fn calendar_filtered_queries_exclude_closed_and_skip_task_deps() {
    let db = Database::open_in_memory().await.expect("db");
    let repo = CalendarRepository::new(db.clone());
    let now = Utc::now();

    let make_event = |title: &str, offset_mins: i64, status: EventStatus| CalendarEvent {
        id: EventId::new(),
        title: title.to_owned(),
        description: String::new(),
        starts_at: now + Duration::minutes(offset_mins),
        ends_at: now + Duration::minutes(offset_mins + 30),
        timezone: "UTC".to_owned(),
        rrule: None,
        status,
        linked_task_id: None,
        routine_id: None,
        created_at: now,
        updated_at: now,
    };

    repo.upsert_event(&make_event("later", 60, EventStatus::Scheduled))
        .await
        .unwrap();
    repo.upsert_event(&make_event("done", 15, EventStatus::Completed))
        .await
        .unwrap();
    repo.upsert_event(&make_event("cancelled", 20, EventStatus::Cancelled))
        .await
        .unwrap();
    repo.upsert_event(&make_event("sooner", 10, EventStatus::Scheduled))
        .await
        .unwrap();

    let scheduled = repo.list_scheduled_events().await.unwrap();
    let titles: Vec<&str> = scheduled.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, vec!["sooner", "later"]);

    let dep_task = TaskRecord {
        id: TaskId::new(),
        title: "dep-done".to_owned(),
        description: String::new(),
        priority: TaskPriority::Low,
        due_at: Some(now + Duration::minutes(5)),
        status: TaskStatus::Done,
        parent_task_id: None,
        dependencies: Vec::new(),
        linked_event_id: None,
        routine_id: None,
        completed_at: Some(now),
        created_at: now,
        updated_at: now,
    };
    repo.upsert_task(&dep_task).await.unwrap();

    let open_with_dep = TaskRecord {
        id: TaskId::new(),
        title: "open-with-dep".to_owned(),
        description: String::new(),
        priority: TaskPriority::High,
        due_at: Some(now + Duration::minutes(30)),
        status: TaskStatus::InProgress,
        parent_task_id: None,
        dependencies: vec![dep_task.id],
        linked_event_id: None,
        routine_id: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    };
    repo.upsert_task(&open_with_dep).await.unwrap();

    let cancelled_task = TaskRecord {
        id: TaskId::new(),
        title: "cancelled-task".to_owned(),
        description: String::new(),
        priority: TaskPriority::Medium,
        due_at: Some(now + Duration::minutes(1)),
        status: TaskStatus::Cancelled,
        parent_task_id: None,
        dependencies: Vec::new(),
        linked_event_id: None,
        routine_id: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    };
    repo.upsert_task(&cancelled_task).await.unwrap();

    let shallow = repo.list_open_tasks_shallow().await.unwrap();
    assert_eq!(shallow.len(), 1);
    assert_eq!(shallow[0].id, open_with_dep.id);
    assert!(
        shallow[0].dependencies.is_empty(),
        "shallow task listing must skip loading task_dependencies"
    );
    db.close().await;
}

#[tokio::test]
async fn signals_context_active_for_scope_filters_and_limits_in_sql() {
    let db = Database::open_in_memory().await.expect("db");
    let repo = SignalRepository::new(db.clone());
    let now = Utc::now();
    let pa = PersonaId::new();
    let pb = PersonaId::new();

    let seed =
        |scope: SignalScope, state: SignalState, salience: f32, inject: bool, dedup: &str| Signal {
            id: SignalId::new(),
            scope,
            kind: SignalKind::Custom {
                category: "ctx".to_owned(),
                metadata_json: serde_json::json!({}),
            },
            severity: SignalSeverity::Advisory,
            state,
            salience: SalienceScore::new(salience),
            dedup_key: dedup.to_owned(),
            title: dedup.to_owned(),
            summary: dedup.to_owned(),
            source_ref: SourceRef::None,
            created_at: now,
            updated_at: now,
            expires_at: None,
            escalation_count: 0,
            inject_into_context: inject,
        };

    // Eligible for persona A
    repo.insert_signal_tx(
        &seed(
            SignalScope::Global,
            SignalState::Active,
            0.90,
            true,
            "g-high",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();
    repo.insert_signal_tx(
        &seed(
            SignalScope::Persona(pa),
            SignalState::Active,
            0.70,
            true,
            "pa-mid",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();
    repo.insert_signal_tx(
        &seed(
            SignalScope::Global,
            SignalState::Active,
            0.50,
            true,
            "g-low",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();
    // Excluded: other persona, low salience, inject=false, non-active
    repo.insert_signal_tx(
        &seed(
            SignalScope::Persona(pb),
            SignalState::Active,
            0.99,
            true,
            "pb-other",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();
    repo.insert_signal_tx(
        &seed(
            SignalScope::Global,
            SignalState::Active,
            0.20,
            true,
            "g-below-min",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();
    repo.insert_signal_tx(
        &seed(
            SignalScope::Global,
            SignalState::Active,
            0.95,
            false,
            "g-no-inject",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();
    repo.insert_signal_tx(
        &seed(
            SignalScope::Global,
            SignalState::Acknowledged {
                acknowledged_at: now,
            },
            0.95,
            true,
            "g-ack",
        ),
        "t",
        "s",
    )
    .await
    .unwrap();

    let rows = repo
        .list_context_active_for_scope(pa, 0.40, 2)
        .await
        .unwrap();
    let keys: Vec<&str> = rows.iter().map(|s| s.dedup_key.as_str()).collect();
    assert_eq!(keys, vec!["g-high", "pa-mid"]);
    db.close().await;
}
