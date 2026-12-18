use chrono::Utc;
use companion_core::{
    AuthorityTier, ConfidenceSource, ConflictKind, ConflictStatus, EpistemicStatus,
    ExtractionMethod, MemoryConflictRecord, MemoryEvidenceLink, MemoryEvidenceRelation,
    MemoryProvenanceRecord, MemoryTransitionKind, MemoryTransitionRecord, PersonaId,
    TemporalValidityKind, VoiceMetadata,
};
use companion_storage::{Database, MemoryIntegrityRepository, PersonaRepository, StorageError};
use sqlx::Row;
use tempfile::tempdir;
use uuid::Uuid;

#[tokio::test]
async fn v7_to_v8_upgrade_and_legacy_backfill_mark_unrecoverable_facts_as_legacy_unverified() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("upgrade_v8.db");
    let pool_url = format!("sqlite://{}?mode=rwc", db_path.display());

    // Build a v7 database + legacy Engram facts + library_files row.
    {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(&pool_url)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);")
            .execute(&pool)
            .await
            .unwrap();
        let pre_migrations = [
            (
                1i64,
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
            (
                7,
                "007_rename_beacons_to_signals",
                include_str!("../migrations/007_rename_beacons_to_signals.sql"),
            ),
        ];
        for (ver, name, sql) in pre_migrations {
            for stmt in sql.split(";\n").map(str::trim).filter(|s| !s.is_empty()) {
                sqlx::query(&format!("{stmt};"))
                    .execute(&pool)
                    .await
                    .unwrap();
            }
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
        sqlx::query(
            "CREATE TABLE facts (
                id TEXT PRIMARY KEY, text TEXT NOT NULL, org_id TEXT NOT NULL, agent_id TEXT,
                user_id TEXT, session_id TEXT, tier TEXT NOT NULL, category TEXT, source TEXT,
                confidence REAL, valid_from TEXT NOT NULL, invalid_at TEXT, created_at TEXT NOT NULL,
                entity_refs TEXT NOT NULL DEFAULT '[]', supersedes TEXT, superseded_by TEXT,
                access_count INTEGER NOT NULL DEFAULT 0, last_accessed TEXT, metadata TEXT NOT NULL DEFAULT '{}'
            );",
        )
        .execute(&pool)
        .await
        .unwrap();

        let now = Utc::now().to_rfc3339();
        let pid = PersonaId::new().to_string();
        let legacy_id = Uuid::new_v4().to_string();
        let lib_fact_id = Uuid::new_v4().to_string();
        let lib_file_id = Uuid::new_v4().to_string();

        sqlx::query(
            "INSERT INTO library_files (id, rel_path, size_bytes, mtime_ns, content_hash, extension, status, chunk_count, updated_at)
             VALUES (?1, 'guide.md', 100, 1, 'abcdef1234567890', 'md', 'ingested', 1, ?2);",
        )
        .bind(&lib_file_id)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO facts (id, text, org_id, user_id, tier, source, confidence, valid_from, created_at)
             VALUES (?1, 'Legacy unverified fact', 'companion', ?2, 'conversation', NULL, 0.99, ?3, ?3);",
        )
        .bind(&legacy_id)
        .bind(&pid)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO facts (id, text, org_id, user_id, tier, source, confidence, valid_from, created_at)
             VALUES (?1, 'Library chunk text', 'companion', 'library', 'knowledge', 'library:guide.md#chunk:0', NULL, ?2, ?2);",
        )
        .bind(&lib_fact_id)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        pool.close().await;
    }

    let db = Database::open(&db_path, 5000).await.unwrap();
    let repo = MemoryIntegrityRepository::new(db.clone());
    let backfilled = repo.backfill_legacy_facts_from_engram().await.unwrap();
    assert_eq!(backfilled, 2);
    // Second run is strictly idempotent.
    assert_eq!(repo.backfill_legacy_facts_from_engram().await.unwrap(), 0);

    let rows = sqlx::query("SELECT fact_id, epistemic_status, authority_tier, legacy_unverified, source_timestamp, confidence FROM memory_fact_provenance")
        .fetch_all(db.pool())
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    for r in rows {
        let status: String = r.try_get("epistemic_status").unwrap();
        let legacy: i64 = r.try_get("legacy_unverified").unwrap();
        let auth: i64 = r.try_get("authority_tier").unwrap();
        if legacy == 1 {
            assert_eq!(status, "unknown");
            assert_ne!(status, "explicit");
            assert_eq!(auth, AuthorityTier::LegacyUnverified.as_i64());
            assert!(
                r.try_get::<Option<String>, _>("source_timestamp")
                    .unwrap()
                    .is_none()
            );
            assert!(r.try_get::<Option<f64>, _>("confidence").unwrap().unwrap() <= 0.50);
        } else {
            assert_eq!(status, "verified");
            assert_eq!(auth, AuthorityTier::VerifiedEvidence.as_i64());
        }
    }
}

#[tokio::test]
async fn failed_transaction_rollback_leaves_zero_partial_state_and_restart_persists_mgi() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("mgi_roundtrip.db");
    let db = Database::open(&db_path, 5000).await.unwrap();
    let persona_repo = PersonaRepository::new(db.clone());
    let p1 = persona_repo
        .create_persona(
            "Clara".into(),
            "You are Clara.".into(),
            None,
            VoiceMetadata::default(),
            [0.0, 0.0, 0.0],
            0.05,
        )
        .await
        .unwrap();
    let p2 = persona_repo
        .create_persona(
            "Other".into(),
            "You are Other.".into(),
            None,
            VoiceMetadata::default(),
            [0.0, 0.0, 0.0],
            0.05,
        )
        .await
        .unwrap();

    let scope1 = format!("companion:{}", p1.id);
    let scope2 = format!("companion:{}", p2.id);
    let repo = MemoryIntegrityRepository::new(db.clone());
    let now = Utc::now();
    let f1 = Uuid::new_v4();
    let f2 = Uuid::new_v4();

    // Failed transaction rollbacks cleanly without leaving partial provenance.
    {
        let mut tx = db.pool().begin().await.unwrap();
        let rec = MemoryProvenanceRecord {
            schema_version: 1,
            fact_id: f1,
            epistemic_status: EpistemicStatus::Explicit,
            authority_tier: AuthorityTier::UserExplicit,
            confidence: Some(0.95),
            base_confidence: 0.95,
            confidence_source: ConfidenceSource::UserExplicit,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: Some(p1.id),
            source_timestamp: Some(now),
            source_quote_or_ref: Some("Sommerfeld has two platforms.".into()),
            extracted_at: now,
            extraction_method: ExtractionMethod::DirectUserStatement,
            supporting_evidence_ids: vec!["msg:1".into()],
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
        MemoryIntegrityRepository::upsert_provenance_in_tx(&mut tx, &scope1, &rec)
            .await
            .unwrap();
        let bad = sqlx::query("INVALID SQL STATEMENT").execute(&mut *tx).await;
        assert!(bad.is_err());
        tx.rollback().await.unwrap();
    }
    assert!(repo.get_provenance(&scope1, f1).await.unwrap().is_none());

    // Commit provenance, transition, conflict, and evidence link, then restart DB.
    {
        let mut tx = db.pool().begin().await.unwrap();
        let rec1 = MemoryProvenanceRecord {
            schema_version: 1,
            fact_id: f1,
            epistemic_status: EpistemicStatus::Explicit,
            authority_tier: AuthorityTier::UserExplicit,
            confidence: Some(0.95),
            base_confidence: 0.95,
            confidence_source: ConfidenceSource::UserExplicit,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: Some(p1.id),
            source_timestamp: Some(now),
            source_quote_or_ref: Some("Sommerfeld has two platforms.".into()),
            extracted_at: now,
            extraction_method: ExtractionMethod::DirectUserStatement,
            supporting_evidence_ids: vec![],
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: Some("superseded".into()),
        };
        let mut rec2 = rec1.clone();
        rec2.fact_id = f2;
        rec2.invalidation_reason = None;
        rec2.extraction_method = ExtractionMethod::ExplicitUserCorrection;
        rec2.source_quote_or_ref = Some("Sommerfeld now has three platforms.".into());
        MemoryIntegrityRepository::upsert_provenance_in_tx(&mut tx, &scope1, &rec1)
            .await
            .unwrap();
        MemoryIntegrityRepository::upsert_provenance_in_tx(&mut tx, &scope1, &rec2)
            .await
            .unwrap();
        MemoryIntegrityRepository::record_transition_in_tx(
            &mut tx,
            &MemoryTransitionRecord {
                id: Uuid::new_v4(),
                scope_key: scope1.clone(),
                from_fact_id: Some(f1),
                to_fact_id: Some(f2),
                transition_kind: MemoryTransitionKind::Supersede,
                effective_at: now,
                recorded_at: now,
                actor: "test".into(),
                reason: "updated platform count".into(),
                evidence_message_id: None,
                conflict_id: None,
                metadata_json: "{}".into(),
            },
        )
        .await
        .unwrap();
        MemoryIntegrityRepository::record_evidence_links_in_tx(
            &mut tx,
            &[MemoryEvidenceLink {
                derived_fact_id: f2,
                source_fact_id: f1,
                scope_key: scope1.clone(),
                relation: MemoryEvidenceRelation::Corroborates,
                created_at: now,
            }],
        )
        .await
        .unwrap();
        let c_id = Uuid::new_v4();
        let c1 = MemoryIntegrityRepository::record_conflict_in_tx(
            &mut tx,
            &MemoryConflictRecord {
                id: c_id,
                scope_key: scope1.clone(),
                fact_a_id: f2,
                fact_b_id: f1,
                conflict_kind: ConflictKind::ValueDrift,
                status: ConflictStatus::Open,
                similarity_score: Some(0.82),
                detector: "test".into(),
                reason: "platform mismatch".into(),
                winning_fact_id: None,
                resolution_note: None,
                detected_at: now,
                resolved_at: None,
                updated_at: now,
            },
        )
        .await
        .unwrap();
        // Idempotent open conflict check with reversed order returns same ID.
        let c2 = MemoryIntegrityRepository::record_conflict_in_tx(
            &mut tx,
            &MemoryConflictRecord {
                id: Uuid::new_v4(),
                scope_key: scope1.clone(),
                fact_a_id: f1,
                fact_b_id: f2,
                conflict_kind: ConflictKind::ValueDrift,
                status: ConflictStatus::Open,
                similarity_score: Some(0.82),
                detector: "test".into(),
                reason: "platform mismatch".into(),
                winning_fact_id: None,
                resolution_note: None,
                detected_at: now,
                resolved_at: None,
                updated_at: now,
            },
        )
        .await
        .unwrap();
        assert_eq!(c1, c2);
        // Seed p2 provenance to test scope isolation on delete.
        let mut p2_rec = rec2.clone();
        p2_rec.source_persona_id = Some(p2.id);
        p2_rec.fact_id = Uuid::new_v4();
        MemoryIntegrityRepository::upsert_provenance_in_tx(&mut tx, &scope2, &p2_rec)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    db.close().await;

    let reopened = Database::open(&db_path, 5000).await.unwrap();
    let repo2 = MemoryIntegrityRepository::new(reopened.clone());
    assert!(repo2.get_provenance(&scope1, f2).await.unwrap().is_some());
    assert!(repo2.get_provenance(&scope2, f2).await.unwrap().is_none());
    assert_eq!(
        repo2
            .walk_supersession_chain(&scope1, f1, 8)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(repo2.list_open_conflicts(&scope1).await.unwrap().len(), 1);
    assert_eq!(
        repo2
            .list_evidence_links_for_derived(&scope1, f2)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        repo2
            .list_evidence_links_for_derived(&scope2, f2)
            .await
            .unwrap()
            .is_empty()
    );

    // Deleting persona 1 deletes scope1 MGI records while preserving scope2.
    PersonaRepository::new(reopened.clone())
        .delete_persona(p1.id)
        .await
        .unwrap();
    assert!(repo2.get_provenance(&scope1, f2).await.unwrap().is_none());
    assert!(repo2.list_open_conflicts(&scope1).await.unwrap().is_empty());
    let rows_p2: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM memory_fact_provenance WHERE scope_key = ?1")
            .bind(&scope2)
            .fetch_one(reopened.pool())
            .await
            .unwrap();
    assert_eq!(rows_p2, 1);
    let _ = StorageError::InvalidOperation("ok".into());
}

#[tokio::test]
async fn verify_repo_persists_epistemic_verdict_counts_and_claim_links() {
    use companion_core::{
        ClaimVerificationOutcome, ClaimVerificationResult, DiscrepancySeverity, MessageId,
        MessageRecord, MessageRole, MessageStatus, VerificationDiscrepancy, VerificationQa,
        VerificationReport, VerificationStatus,
    };
    use companion_storage::{ChatRepository, VerifyRepository};

    let db = Database::open_in_memory().await.unwrap();
    let p = PersonaRepository::new(db.clone())
        .create_persona(
            "Vera".into(),
            "prompt".into(),
            None,
            Default::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .unwrap();
    let chat = ChatRepository::new(db.clone());
    let conv = chat.create_conversation(p.id, "Check").await.unwrap();
    let mid = MessageId::new();
    chat.insert_message(&MessageRecord {
        id: mid,
        conversation_id: conv.id,
        persona_id: p.id,
        role: MessageRole::Assistant,
        content: "Answer".into(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    })
    .await
    .unwrap();

    let vr = VerifyRepository::new(db.clone());
    let rep = VerificationReport {
        message_id: mid,
        qa_items: vec![VerificationQa {
            question: "Q1".into(),
            evidence_snippets: vec!["E1".into()],
            evidence_sources: vec!["turn:1".into()],
            independent_answer: "A1".into(),
        }],
        discrepancies: vec![VerificationDiscrepancy {
            claim: "C2".into(),
            expected_from_evidence: "E2".into(),
            severity: DiscrepancySeverity::Contradiction,
            evidence_refs: vec!["turn:2".into()],
        }],
        was_revised: true,
        status: VerificationStatus::Completed,
        claim_verdicts: vec![
            ClaimVerificationResult {
                claim: "C1".into(),
                outcome: ClaimVerificationOutcome::Supported,
                evidence_refs: vec!["turn:1".into()],
                notes: None,
            },
            ClaimVerificationResult {
                claim: "C2".into(),
                outcome: ClaimVerificationOutcome::Contradicted,
                evidence_refs: vec!["turn:2".into()],
                notes: None,
            },
        ],
        created_at: Utc::now(),
    };
    vr.save_report(&rep).await.unwrap();

    let row = sqlx::query(
        "SELECT epistemic_verdict, grounded_claim_count, contradiction_count FROM message_verifications WHERE message_id = ?1",
    ).bind(mid.to_string()).fetch_one(db.pool()).await.unwrap();
    assert_eq!(row.get::<String, _>("epistemic_verdict"), "contradicted");
    assert_eq!(row.get::<i64, _>("grounded_claim_count"), 1);
    assert_eq!(row.get::<i64, _>("contradiction_count"), 1);

    let link_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM verification_claim_links WHERE message_id = ?1")
            .bind(mid.to_string())
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(link_count, 2);
}
