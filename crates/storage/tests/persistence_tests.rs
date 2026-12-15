//! Integration tests verifying SQLite WAL mode, migrations, restart recovery, and cascades.

use chrono::Utc;
use companion_core::{
    LibraryFileId, LibraryFileRecord, LibraryFileStatus, MessageId, MessageRecord, MessageRole,
    MessageStatus, VoiceMetadata,
};
use companion_storage::{
    ChatRepository, Database, LibraryRepository, PersonaRepository, StorageError,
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
