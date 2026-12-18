//! Wave 2 MGI retrieval tests: exclusion, historical cues, distractors, and 100/1k/5k benchmarks.

use std::time::Instant;

use chrono::{Duration, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, EPISTEMIC_SCHEMA_VERSION, EpistemicStatus, EventBus,
    ExtractionMethod, MemoryProvenanceRecord, PersonaId, TemporalValidityKind,
};
use companion_memory::{EngramMemoryService, persona_scope};
use companion_storage::Database;
use engram::{Fact, MemoryTier};
use tempfile::tempdir;
use uuid::Uuid;

fn make_prov(
    persona_id: PersonaId,
    status: EpistemicStatus,
    tier: AuthorityTier,
    quote: Option<&str>,
) -> MemoryProvenanceRecord {
    let now = Utc::now();
    MemoryProvenanceRecord {
        schema_version: EPISTEMIC_SCHEMA_VERSION,
        fact_id: Uuid::nil(),
        epistemic_status: status,
        authority_tier: tier,
        confidence: Some(status.confidence_ceiling()),
        base_confidence: status.confidence_ceiling(),
        confidence_source: ConfidenceSource::DeterministicRule,
        source_conversation_id: None,
        source_message_id: None,
        source_persona_id: Some(persona_id),
        source_timestamp: Some(now),
        source_quote_or_ref: quote.map(str::to_owned),
        extracted_at: now,
        extraction_method: ExtractionMethod::DirectUserStatement,
        supporting_evidence_ids: vec!["msg:test".to_owned()],
        legacy_unverified: false,
        temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
        summarized_at: None,
        last_decayed_at: None,
        invalidation_reason: None,
    }
}

#[tokio::test]
async fn retrieval_excludes_superseded_deduplicates_isolates_and_separates_historical() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let p1 = PersonaId::new();
    let p2 = PersonaId::new();

    svc.store_fact_with_provenance(
        p1,
        "Sommerfeld station currently has two passenger platforms.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:t1"),
        make_prov(
            p1,
            EpistemicStatus::Explicit,
            AuthorityTier::UserExplicit,
            Some("two platforms"),
        ),
    )
    .await
    .unwrap();
    svc.store_fact_with_provenance(
        p1,
        "Sommerfeld station now has three passenger platforms instead of two.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:t2"),
        make_prov(
            p1,
            EpistemicStatus::Explicit,
            AuthorityTier::UserExplicit,
            Some("now has three platforms instead of two"),
        ),
    )
    .await
    .unwrap();

    // Near-duplicate phrasing with punctuation variation must dedup.
    svc.store_fact(
        p1,
        "Alice leads the traction motor retrofit team.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:t3"),
    )
    .await
    .unwrap();
    svc.store_fact(
        p1,
        "Alice leads the traction motor retrofit team",
        MemoryTier::Conversation,
        Some("fact"),
        Some("user:t4"),
    )
    .await
    .unwrap();

    // Other persona secret + shared library doc.
    svc.store_fact(
        p2,
        "Secret other persona station has nine platforms.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:p2"),
    )
    .await
    .unwrap();
    svc.store_library_chunk_with_provenance(
        "Railway handbook specifies standard gauge 1435mm for Sommerfeld sidings.",
        "library:manual.md#chunk:0",
        "manual.md",
    )
    .await
    .unwrap();

    // Ordinary current query: superseded "two" must NOT appear in `current` or `historical`.
    let current_bundle = svc
        .recall_evidence_for_turn(p1, "Sommerfeld station passenger platforms", 8, true)
        .await
        .unwrap();
    assert!(
        current_bundle
            .current
            .iter()
            .any(|e| e.fact.text.contains("three passenger platforms"))
    );
    assert!(
        !current_bundle
            .current
            .iter()
            .any(|e| e.fact.text.contains("two passenger platforms"))
    );
    assert!(
        !current_bundle
            .current
            .iter()
            .any(|e| e.fact.text.contains("nine platforms"))
    );
    assert!(current_bundle.historical.is_empty());

    // Historical cue: "two passenger platforms" surfaces strictly inside `historical`, not `current`.
    let hist_bundle = svc
        .recall_evidence_for_turn(
            p1,
            "How many platforms did Sommerfeld station previously have before expansion?",
            8,
            true,
        )
        .await
        .unwrap();
    assert!(
        hist_bundle
            .historical
            .iter()
            .any(|e| e.fact.text.contains("two passenger platforms") && e.is_historical)
    );
    assert!(
        !hist_bundle
            .current
            .iter()
            .any(|e| e.fact.text.contains("two passenger platforms"))
    );

    // Deduplication: "Alice leads..." appears only once.
    let alice_hits: Vec<_> = svc
        .recall_for_turn(p1, "Alice traction motor retrofit team", 8)
        .await
        .unwrap()
        .into_iter()
        .filter(|f| f.text.contains("Alice leads"))
        .collect();
    assert_eq!(alice_hits.len(), 1);
}

#[tokio::test]
async fn adversarial_ten_similar_distractors_rank_below_authoritative_target() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let pid = PersonaId::new();

    for i in 0..10 {
        svc.store_fact_with_provenance(
            pid,
            &format!("Draft hypothesis {i}: Sommerfeld signal tower code might be SIG-{i}00."),
            MemoryTier::Conversation,
            Some("speculation"),
            None,
            make_prov(
                pid,
                EpistemicStatus::Hypothetical,
                AuthorityTier::HypotheticalSpeculative,
                None,
            ),
        )
        .await
        .unwrap();
    }
    svc.store_fact_with_provenance(
        pid,
        "Sommerfeld signal tower interlocking code is INT-42B.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:confirmed"),
        make_prov(
            pid,
            EpistemicStatus::Explicit,
            AuthorityTier::UserExplicit,
            Some("Sommerfeld signal tower interlocking code is INT-42B."),
        ),
    )
    .await
    .unwrap();

    let bundle = svc
        .recall_evidence_for_turn(
            pid,
            "What is the Sommerfeld signal tower interlocking code?",
            5,
            false,
        )
        .await
        .unwrap();
    assert!(!bundle.current.is_empty());
    assert!(
        bundle.current[0].fact.text.contains("INT-42B"),
        "expected authoritative target first, got: {:?}",
        bundle
            .current
            .iter()
            .map(|e| &e.fact.text)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn controlled_corpus_precision_and_recall_at_100_1000_and_5000_memories() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("corpus_bench.db");
    let pid = PersonaId::new();
    let scope = persona_scope(pid);

    let targets = [
        (
            "Who maintains the Cedar Creek cantilever viaduct?",
            "Engineer Clara Vance inspects Cedar Creek cantilever viaduct every spring.",
        ),
        (
            "What voltage powers the Pinehurst trolley line?",
            "Pinehurst trolley line operates at 600 volts direct current.",
        ),
        (
            "Which depot stores winter sandbags?",
            "Depot Northwall B7 stores four hundred winter sandbags.",
        ),
        (
            "When was the Silverton foundry kiln relined?",
            "Silverton foundry kiln number two was relined in October 2024.",
        ),
        (
            "What alloy is used in coupling pins?",
            "Coupling pins use normalized 4140 chromoly steel alloy.",
        ),
    ];

    for tier_size in [100usize, 1000usize, 5000usize] {
        let mut db = Database::open(&db_path, 5000).await.unwrap();
        let svc = EngramMemoryService::open(&db, EventBus::default())
            .await
            .unwrap();
        let base_ts = Utc::now() - Duration::days(30);

        let existing_count = svc.list_persona_facts(pid).await.unwrap().len();
        if existing_count == 0 {
            for (_, fact_text) in targets {
                svc.store_fact_with_provenance(
                    pid,
                    fact_text,
                    MemoryTier::Knowledge,
                    Some("fact"),
                    Some("user:gold"),
                    make_prov(
                        pid,
                        EpistemicStatus::Explicit,
                        AuthorityTier::UserExplicit,
                        Some(fact_text),
                    ),
                )
                .await
                .unwrap();
            }
        }
        let need_bg = tier_size.saturating_sub(svc.list_persona_facts(pid).await.unwrap().len());
        if need_bg > 0 {
            let mut tx = db.pool().begin().await.unwrap();
            for i in 0..need_bg {
                let fid = Uuid::new_v4();
                let ts = (base_ts + Duration::seconds(i as i64)).to_rfc3339();
                let text = format!(
                    "Archive log entry {i}: Freight consist unit {i} departed siding {} carrying ballast.",
                    i % 47
                );
                let _ = Fact::new(&text, scope.clone());
                sqlx::query(
                    "INSERT INTO facts (
                        id, text, org_id, agent_id, user_id, session_id, tier, category, source,
                        confidence, valid_from, invalid_at, created_at, entity_refs, supersedes,
                        superseded_by, access_count, last_accessed, metadata
                    ) VALUES (?1, ?2, ?3, NULL, ?4, NULL, 'conversation', 'archive', 'user:bulk', 0.85, ?5, NULL, ?5, '[]', NULL, NULL, 0, NULL, '{}')",
                )
                .bind(fid.to_string())
                .bind(text)
                .bind(&scope.org_id)
                .bind(scope.user_id.as_deref())
                .bind(&ts)
                .execute(&mut *tx)
                .await
                .unwrap();
            }
            tx.commit().await.unwrap();
        }
        drop(svc);
        drop(db);

        // Reopen cleanly so backfill & vector reconciliation index every newly seeded row.
        db = Database::open(&db_path, 5000).await.unwrap();
        let svc = EngramMemoryService::open(&db, EventBus::default())
            .await
            .unwrap();

        let t0 = Instant::now();
        let mut hits = 0usize;
        for (query, expected_substr) in targets {
            let res = svc
                .recall_evidence_for_turn(pid, query, 5, false)
                .await
                .unwrap();
            let key_token = expected_substr
                .split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
            if res.current.iter().any(|e| e.fact.text.contains(&key_token)) {
                hits += 1;
            }
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "[MGI-RETRIEVAL-BENCH] corpus={tier_size} recall@5={hits}/{} total_ms={elapsed_ms:.2}",
            targets.len()
        );
        assert!(
            hits >= 4,
            "corpus={tier_size} recall@5 degraded to {hits}/{}",
            targets.len()
        );
    }
}
