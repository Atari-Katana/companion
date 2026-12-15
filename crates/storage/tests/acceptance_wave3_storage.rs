//! Wave 3 Stage B acceptance tests for `crates/storage` (`ISS-022`).

use chrono::Utc;
use companion_core::{
    Beacon, BeaconId, BeaconKind, BeaconScope, BeaconSeverity, BeaconState, PersonaId,
    SalienceScore, SourceRef,
};
use companion_storage::{BeaconRepository, Database, StorageError};
use sqlx::Row;
use sqlx::sqlite::SqliteConnectOptions;

#[tokio::test]
async fn accept_malformed_scope_key_returns_corrupt_data() {
    let db = Database::open_in_memory().await.expect("db");
    let repo = BeaconRepository::new(db.clone());
    let bad_id = uuid::Uuid::now_v7().to_string();
    let now_str = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO attention_beacons (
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
                field: "attention_beacons.scope_key",
                ..
            }
        ),
        "expected CorruptData for attention_beacons.scope_key, got: {err:?}"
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
    assert_eq!(max_ver, 6, "migration 006 must be applied on upgrade");

    // Step 3: Insert open beacons with identical dedup_key under Persona A and Persona B.
    let repo = BeaconRepository::new(db.clone());
    let now = Utc::now();
    let pa = PersonaId::new();
    let pb = PersonaId::new();
    for (scope, title) in [
        (BeaconScope::Persona(pa), "A"),
        (BeaconScope::Persona(pb), "B"),
    ] {
        let b = Beacon {
            id: BeaconId::new(),
            scope,
            kind: BeaconKind::Custom {
                category: "upgrade".to_owned(),
                metadata_json: serde_json::json!({}),
            },
            severity: BeaconSeverity::Advisory,
            state: BeaconState::Active,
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
        repo.insert_beacon_tx(&b, "test", "seed").await.unwrap();
    }

    assert!(
        repo.find_open_by_scope_and_dedup_key(BeaconScope::Persona(pa), "shared:upgrade:key")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        repo.find_open_by_scope_and_dedup_key(BeaconScope::Persona(pb), "shared:upgrade:key")
            .await
            .unwrap()
            .is_some()
    );
    db.close().await;
}
