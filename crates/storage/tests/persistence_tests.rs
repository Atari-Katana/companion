//! Integration tests verifying SQLite WAL mode, migrations, restart recovery, and cascades.

use chrono::Utc;
use companion_core::{
    LibraryFileId, LibraryFileRecord, LibraryFileStatus, MessageId, MessageRecord, MessageRole,
    MessageStatus, SignalId, SignalKind, SignalRule, SignalSeverity, SourceRef, VoiceMetadata,
};
use companion_storage::{
    ChatRepository, Database, LibraryRepository, PersonaRepository, SignalRepository, StorageError,
};

#[tokio::test]
async fn wal_mode_restart_recovery_and_redundant_write_avoidance() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("companion.db");

    let (persona_id, conv_id) = {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        assert_eq!(
            db.journal_mode()
                .await
                .expect("journal_mode")
                .to_lowercase(),
            "wal"
        );

        let repo = ChatRepository::new(db.clone());
        let pid = repo
            .ensure_default_persona()
            .await
            .expect("default persona");

        assert!(
            repo.set_app_state("active_tab", "\"chat\"")
                .await
                .expect("first write")
        );
        assert!(
            !repo
                .set_app_state("active_tab", "\"chat\"")
                .await
                .expect("skip unchanged")
        );
        assert!(
            repo.set_app_state("active_tab", "\"settings\"")
                .await
                .expect("changed write")
        );

        let conv = repo
            .create_conversation(pid, "Phase 1 Session")
            .await
            .expect("create conv");
        let user_msg = MessageRecord {
            id: MessageId::new(),
            conversation_id: conv.id,
            persona_id: pid,
            role: MessageRole::User,
            content: "Explain WAL mode".to_owned(),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: Utc::now(),
        };
        let asst_msg = MessageRecord {
            id: MessageId::new(),
            conversation_id: conv.id,
            persona_id: pid,
            role: MessageRole::Assistant,
            content: "WAL writes changes to an append-only log.".to_owned(),
            reasoning_content: Some("Internal thought: keep explanation crisp.".to_owned()),
            status: MessageStatus::Completed,
            token_count: Some(12),
            created_at: Utc::now(),
        };
        repo.insert_message(&user_msg)
            .await
            .expect("insert user msg");
        repo.insert_message(&asst_msg)
            .await
            .expect("insert asst msg");

        db.close().await;
        (pid, conv.id)
    };

    // Reopen fresh pool simulating app restart
    let db2 = Database::open(&db_path, 5000).await.expect("reopen db");
    let repo2 = ChatRepository::new(db2.clone());

    let restored_pid = repo2
        .ensure_default_persona()
        .await
        .expect("restore persona");
    assert_eq!(restored_pid, persona_id);
    assert_eq!(
        repo2
            .get_app_state("active_tab")
            .await
            .expect("get state")
            .as_deref(),
        Some("\"settings\"")
    );

    let convs = repo2
        .list_conversations(persona_id)
        .await
        .expect("list convs");
    assert_eq!(convs.len(), 1);
    assert_eq!(convs[0].id, conv_id);

    let msgs = repo2.list_messages(conv_id).await.expect("list msgs");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content, "Explain WAL mode");
    assert_eq!(msgs[1].content, "WAL writes changes to an append-only log.");
    assert_eq!(
        msgs[1].reasoning_content.as_deref(),
        Some("Internal thought: keep explanation crisp.")
    );
    assert_eq!(msgs[1].token_count, Some(12));
    db2.close().await;
}

#[tokio::test]
async fn foreign_key_cascade_deletes_messages_with_conversation() {
    let db = Database::open_in_memory().await.expect("in memory db");
    let repo = ChatRepository::new(db.clone());
    let pid = repo.ensure_default_persona().await.expect("persona");
    let conv = repo
        .create_conversation(pid, "Cascade")
        .await
        .expect("conv");

    repo.insert_message(&MessageRecord {
        id: MessageId::new(),
        conversation_id: conv.id,
        persona_id: pid,
        role: MessageRole::User,
        content: "hello".to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    })
    .await
    .expect("insert");

    sqlx::query("DELETE FROM conversations WHERE id = ?1;")
        .bind(conv.id.to_string())
        .execute(db.pool())
        .await
        .expect("delete conv");

    let remaining = repo.list_messages(conv.id).await.expect("list msgs");
    assert!(remaining.is_empty());
}

#[tokio::test]
async fn persona_crud_safeguarded_delete_and_emotion_snapshot_persistence() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("persona.db");

    let (p1_id, p2_id) = {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        let chat_repo = ChatRepository::new(db.clone());
        let p_repo = PersonaRepository::new(db.clone());

        let p1 = chat_repo.ensure_default_persona().await.expect("default");
        // Cannot delete sole remaining persona
        let err = p_repo.delete_persona(p1).await.expect_err("must guard");
        assert!(matches!(err, StorageError::InvalidOperation(_)));

        let p2 = p_repo
            .create_persona(
                "Astra".to_owned(),
                "Analytical research partner.".to_owned(),
                None,
                VoiceMetadata {
                    provider_label: "piper".to_owned(),
                    voice_id: "en_US-amy".to_owned(),
                    ..Default::default()
                },
                [0.2, 0.1, 0.3],
                0.08,
            )
            .await
            .expect("create p2");

        assert!(
            p_repo
                .save_emotion_snapshot(p2.id, "{\"pleasure\":0.4}")
                .await
                .expect("save snap")
        );
        assert!(
            !p_repo
                .save_emotion_snapshot(p2.id, "{\"pleasure\":0.4}")
                .await
                .expect("skip redundant snap")
        );

        db.close().await;
        (p1, p2.id)
    };

    let db2 = Database::open(&db_path, 5000).await.expect("reopen");
    let p_repo2 = PersonaRepository::new(db2.clone());
    let list = p_repo2.list_personas().await.expect("list");
    assert_eq!(list.len(), 2);
    let p2 = p_repo2
        .get_persona(p2_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(p2.name, "Astra");
    assert_eq!(p2.voice_config.voice_id, "en_US-amy");
    assert_eq!(
        p_repo2
            .load_emotion_snapshot(p2_id)
            .await
            .expect("snap")
            .as_deref(),
        Some("{\"pleasure\":0.4}")
    );
    p_repo2.delete_persona(p2_id).await.expect("delete p2");
    assert_eq!(p_repo2.list_personas().await.expect("list").len(), 1);
    assert!(p_repo2.delete_persona(p1_id).await.is_err());
    db2.close().await;
}

#[tokio::test]
async fn library_mark_ingested_refuses_declined_and_delete_by_rel_path_works() {
    let db = Database::open_in_memory().await.expect("open db");
    let lib_repo = LibraryRepository::new(db.clone());
    let now = Utc::now();
    let rec = LibraryFileRecord {
        id: LibraryFileId::new(),
        rel_path: "declined_doc.md".to_owned(),
        size_bytes: 42,
        mtime_ns: 1234,
        content_hash: Some("abc".to_owned()),
        extension: "md".to_owned(),
        status: LibraryFileStatus::New,
        deferred_until: None,
        declined_at: None,
        chunk_count: 0,
        last_error: None,
        updated_at: now,
    };
    let cid = lib_repo.upsert_file_canonical(&rec).await.expect("upsert");
    lib_repo.mark_declined(cid, now).await.expect("decline");

    let err = lib_repo
        .mark_ingested(cid, "def", 3, now)
        .await
        .expect_err("mark_ingested must refuse Declined");
    assert!(err.to_string().contains("declined"));

    let row = lib_repo.get_by_id(cid).await.expect("get").expect("exists");
    assert_eq!(row.status, LibraryFileStatus::Declined);

    assert!(
        lib_repo
            .delete_by_rel_path("declined_doc.md")
            .await
            .expect("delete")
    );
    assert!(
        lib_repo
            .get_by_id(cid)
            .await
            .expect("get after delete")
            .is_none()
    );
}

#[tokio::test]
async fn migration_007_preserves_legacy_beacon_rows_as_signals() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("legacy_beacons.db");
    let sig_id = SignalId::new();
    let now = Utc::now().to_rfc3339();

    {
        let opts = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("raw connect");
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );",
        )
        .execute(&pool)
        .await
        .expect("create schema_migrations");

        let pre_migs: &[(i64, &str, &str)] = &[
            (
                1,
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
            (
                6,
                "006_beacon_scope_isolation",
                include_str!("../migrations/006_beacon_scope_isolation.sql"),
            ),
        ];
        for &(ver, name, sql) in pre_migs {
            sqlx::raw_sql(sql).execute(&pool).await.expect(name);
            sqlx::query(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3);",
            )
            .bind(ver)
            .bind(name)
            .bind(&now)
            .execute(&pool)
            .await
            .expect("record pre-migration");
        }

        let kind_json = serde_json::to_string(&SignalKind::Custom {
            category: "legacy".to_owned(),
            metadata_json: serde_json::Value::Null,
        })
        .unwrap();
        let state_json = r#"{"state":"active"}"#;
        let src_json = serde_json::to_string(&SourceRef::None).unwrap();
        sqlx::query(
            "INSERT INTO attention_beacons (
                id, scope_key, kind_key, kind_json, severity, state_kind, state_json, salience,
                dedup_key, title, summary, source_ref_json, created_at, updated_at, expires_at,
                escalation_count, inject_into_context
            ) VALUES (?1, 'global', 'custom', ?2, 2, 'active', ?3, 0.75, 'legacy-dedup',
                      'Legacy row', 'Preserved across migration 007', ?4, ?5, ?5, NULL, 0, 1);",
        )
        .bind(sig_id.to_string())
        .bind(kind_json)
        .bind(state_json)
        .bind(src_json)
        .bind(&now)
        .execute(&pool)
        .await
        .expect("insert legacy beacon");

        sqlx::query(
            "INSERT INTO beacon_events (event_id, beacon_id, from_state, to_state, actor, reason, timestamp)
             VALUES (?1, ?2, 'created', 'active', 'test', 'legacy seed', ?3);",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(sig_id.to_string())
        .bind(&now)
        .execute(&pool)
        .await
        .expect("insert legacy beacon_event");

        sqlx::query(
            "INSERT INTO beacon_rules (kind_key, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context)
             VALUES ('custom', 1, 1, 120, 0, 1);",
        )
        .execute(&pool)
        .await
        .expect("insert legacy beacon_rule");
        pool.close().await;
    }

    let db = Database::open(&db_path, 5000)
        .await
        .expect("upgrade via migration 007");
    let repo = SignalRepository::new(db.clone());
    let loaded = repo
        .get_signal(sig_id)
        .await
        .expect("get_signal")
        .expect("row survived");
    assert_eq!(loaded.title, "Legacy row");
    assert_eq!(loaded.severity, SignalSeverity::Actionable);
    let events = repo.list_events(sig_id).await.expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].signal_id, sig_id);
    let rule: SignalRule = repo
        .load_or_default_rule("custom")
        .await
        .expect("load_or_default_rule");
    assert_eq!(rule.cooldown_secs, 120);
    db.close().await;
}

#[tokio::test]
async fn ensure_default_persona_seeds_clara_v3_and_preserves_custom_persona() {
    let db = Database::open_in_memory().await.expect("open db");
    let chat = ChatRepository::new(db.clone());
    let personas = PersonaRepository::new(db.clone());

    let default_id = chat.ensure_default_persona().await.expect("seed default");
    let clara = personas
        .get_persona(default_id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(clara.name, companion_core::DEFAULT_PERSONA_NAME);
    assert_eq!(
        clara.system_prompt,
        companion_core::CLARA_CANONICAL_PERSONA_KERNEL
    );
    // Repeated startup calls stay idempotent without overwriting or duplicating.
    assert_eq!(chat.ensure_default_persona().await.unwrap(), default_id);

    // Custom persona remains isolated when active on another fresh DB.
    let db_custom = Database::open_in_memory().await.expect("open custom db");
    let p_repo2 = PersonaRepository::new(db_custom.clone());
    let c_repo2 = ChatRepository::new(db_custom.clone());
    let custom = p_repo2
        .create_persona(
            "Custom Archivist".into(),
            "Custom system prompt".into(),
            None,
            VoiceMetadata::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .expect("create custom");
    assert_eq!(c_repo2.ensure_default_persona().await.unwrap(), custom.id);
    assert_eq!(p_repo2.list_personas().await.unwrap().len(), 1);
}
