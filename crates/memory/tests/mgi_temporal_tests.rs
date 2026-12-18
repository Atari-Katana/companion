//! Wave 1 MGI integration tests: temporal supersession, conflicts, authority, and grounding.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, ConflictKind, ConflictStatus, ConversationId, EngineConfig,
    EpistemicStatus, EventBus, ExtractionMethod, MemoryProvenanceRecord, MessageId, PersonaId,
    TemporalValidityKind,
};
use companion_engine::DreadnoughtClient;
use companion_memory::epistemic::classify_clause_grounding;
use companion_memory::{EngramMemoryService, ExtractionTurnContext};
use companion_storage::Database;
use engram::MemoryTier;
use tempfile::tempdir;
use uuid::Uuid;

fn spawn_sequence_http_json(responses: Vec<String>) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock listener");
    let addr = listener.local_addr().expect("local addr");
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0_u8; 16384];
            let _ = stream.read(&mut buf);
            let next = {
                let mut q = queue.lock().expect("mock lock");
                q.pop_front()
            };
            let Some(content) = next else {
                break;
            };
            let body = serde_json::json!({
                "id": "chatcmpl-mgi-test",
                "model": "mock-model",
                "choices": [{
                    "message": { "role": "assistant", "content": content },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 12 }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}")
}

fn mock_client(responses: Vec<String>) -> DreadnoughtClient {
    DreadnoughtClient::new(EngineConfig {
        base_url: spawn_sequence_http_json(responses),
        ..Default::default()
    })
    .expect("mock client")
}

fn turn_ctx(persona_id: PersonaId, ts: chrono::DateTime<Utc>) -> ExtractionTurnContext {
    ExtractionTurnContext {
        conversation_id: Some(ConversationId::new()),
        user_message_id: Some(MessageId::new()),
        assistant_message_id: Some(MessageId::new()),
        persona_id,
        user_timestamp: ts,
        persistence_category: Some("LongTermSemantic".to_owned()),
        model_id: None,
    }
}

#[tokio::test]
async fn sommerfeld_station_supersession_end_to_end_and_restart_persistence() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sommerfeld_mgi.db");
    let t0 = Utc::now() - Duration::hours(2);
    let t1 = t0 + Duration::hours(1);
    let t2 = t1 + Duration::minutes(15);

    let p1 = PersonaId::new();
    let p2 = PersonaId::new();

    let extract_1 = serde_json::json!({
        "facts": [{
            "text": "Sommerfeld station currently has two passenger platforms.",
            "category": "fact",
            "confidence": 0.95,
            "speaker": "user",
            "epistemic_status": "explicit",
            "source_quote": "Sommerfeld station currently has two passenger platforms."
        }]
    })
    .to_string();
    let extract_2 = serde_json::json!({
        "facts": [{
            "text": "Sommerfeld station has three passenger platforms.",
            "category": "fact",
            "confidence": 0.96,
            "speaker": "user",
            "epistemic_status": "explicit",
            "source_quote": "Sommerfeld station now has three passenger platforms instead of two."
        }]
    })
    .to_string();
    let extract_dup = serde_json::json!({
        "facts": [{
            "text": "Sommerfeld station has three passenger platforms.",
            "category": "fact",
            "confidence": 0.94,
            "speaker": "user"
        }]
    })
    .to_string();

    let client = mock_client(vec![extract_1.clone(), extract_2, extract_dup, extract_1]);

    let (id_old, id_new) = {
        let db = Database::open(&db_path, 5000).await.unwrap();
        let svc = EngramMemoryService::open(&db, EventBus::default())
            .await
            .unwrap();

        let ids1 = svc
            .extract_turn_facts_with_context(
                "Sommerfeld station currently has two passenger platforms.",
                "Noted.",
                &client,
                turn_ctx(p1, t0),
            )
            .await
            .unwrap();
        assert_eq!(ids1.len(), 1);

        let ids2 = svc
            .extract_turn_facts_with_context(
                "Sommerfeld station now has three passenger platforms instead of two.",
                "Got it, three platforms now.",
                &client,
                turn_ctx(p1, t1),
            )
            .await
            .unwrap();
        assert_eq!(ids2.len(), 1);

        let current = svc
            .recall_for_turn(
                p1,
                "How many passenger platforms does Sommerfeld station have?",
                10,
            )
            .await
            .unwrap();
        assert_eq!(
            current.len(),
            1,
            "only current fact may be recalled: {current:?}"
        );
        assert!(current[0].text.contains("three"));
        assert!(!current[0].text.contains("two"));

        let hist_as_of = svc
            .recall_as_of(
                p1,
                "Sommerfeld station platforms",
                t0 + Duration::seconds(10),
                10,
            )
            .await
            .unwrap();
        assert!(hist_as_of.iter().any(|f| f.text.contains("two")));
        assert!(!hist_as_of.iter().any(|f| f.text.contains("three")));

        let history = svc
            .list_fact_history(p1, Some("Sommerfeld"), 10)
            .await
            .unwrap();
        assert_eq!(history.len(), 2);

        let chain = svc.get_supersession_chain(p1, ids2[0]).await.unwrap();
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].id, ids1[0]);
        assert_eq!(chain[1].id, ids2[0]);

        // Repeated extraction must not create a duplicate active fact.
        let ids_dup = svc
            .extract_turn_facts_with_context(
                "Sommerfeld station has three passenger platforms.",
                "Understood.",
                &client,
                turn_ctx(p1, t2),
            )
            .await
            .unwrap();
        assert_eq!(ids_dup, vec![ids2[0]]);
        assert_eq!(svc.list_persona_facts(p1).await.unwrap().len(), 1);

        // Persona isolation: p2 sees nothing and cannot affect p1.
        assert!(
            svc.recall_for_turn(p2, "Sommerfeld station", 10)
                .await
                .unwrap()
                .is_empty()
        );
        let p2_ids = svc
            .extract_turn_facts_with_context(
                "Sommerfeld station currently has two passenger platforms.",
                "Noted.",
                &client,
                turn_ctx(p2, t2),
            )
            .await
            .unwrap();
        assert_eq!(p2_ids.len(), 1);
        assert_ne!(p2_ids[0], ids1[0]);

        (ids1[0], ids2[0])
    };

    // Reopen persisted SQLite DB from disk and verify supersession survives restart.
    let db_reopened = Database::open(&db_path, 5000).await.unwrap();
    let svc_reopened = EngramMemoryService::open(&db_reopened, EventBus::default())
        .await
        .unwrap();
    let current_after_restart = svc_reopened
        .recall_for_turn(p1, "How many platforms does Sommerfeld station have?", 10)
        .await
        .unwrap();
    assert_eq!(current_after_restart.len(), 1);
    assert_eq!(current_after_restart[0].id, id_new);
    assert!(current_after_restart[0].text.contains("three"));

    let chain_after = svc_reopened
        .get_supersession_chain(p1, id_new)
        .await
        .unwrap();
    assert_eq!(chain_after.len(), 2);
    assert_eq!(chain_after[0].id, id_old);
}

#[tokio::test]
async fn ambiguous_contradiction_retains_both_and_opens_conflict_until_resolved() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let pid = PersonaId::new();

    let id1 = svc
        .store_fact(
            pid,
            "Sommerfeld layout uses HO scale.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("user:turn1"),
        )
        .await
        .unwrap();
    let id2 = svc
        .store_fact(
            pid,
            "Sommerfeld layout uses N scale.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("user:turn2"),
        )
        .await
        .unwrap();
    assert_ne!(id1, id2);

    // Without explicit update framing, neither is auto-superseded and an Open conflict exists.
    assert_eq!(svc.list_persona_facts(pid).await.unwrap().len(), 2);
    let conflicts = svc.list_open_conflicts(pid).await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].conflict_kind, ConflictKind::ValueDrift);
    assert_eq!(conflicts[0].status, ConflictStatus::Open);

    svc.resolve_conflict(
        pid,
        conflicts[0].id,
        ConflictStatus::ResolvedKeepB,
        Some(id2),
        Some("User confirmed N scale"),
    )
    .await
    .unwrap();
    assert!(svc.list_open_conflicts(pid).await.unwrap().is_empty());
    let valid_after = svc.list_persona_facts(pid).await.unwrap();
    assert_eq!(valid_after.len(), 1);
    assert_eq!(valid_after[0].id, id2);
}

#[tokio::test]
async fn lower_authority_tool_cannot_supersede_explicit_user_truth() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let pid = PersonaId::new();
    let t0 = Utc::now() - Duration::minutes(10);

    let explicit_prov = MemoryProvenanceRecord {
        schema_version: 1,
        fact_id: Uuid::nil(),
        epistemic_status: EpistemicStatus::Explicit,
        authority_tier: AuthorityTier::UserExplicit,
        confidence: Some(0.95),
        base_confidence: 0.95,
        confidence_source: ConfidenceSource::UserExplicit,
        source_conversation_id: None,
        source_message_id: None,
        source_persona_id: Some(pid),
        source_timestamp: Some(t0),
        source_quote_or_ref: Some("Sommerfeld station currently has two platforms.".into()),
        extracted_at: t0,
        extraction_method: ExtractionMethod::DirectUserStatement,
        supporting_evidence_ids: vec!["msg:1".into()],
        legacy_unverified: false,
        temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
        summarized_at: None,
        last_decayed_at: None,
        invalidation_reason: None,
    };

    let explicit_id = svc
        .store_fact_with_provenance(
            pid,
            "Sommerfeld station has two passenger platforms.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("user:turn1"),
            explicit_prov,
        )
        .await
        .unwrap();

    // Even with explicit update framing, AgentToolAsserted (25) < UserExplicit (50).
    let tool_id = svc
        .store_fact(
            pid,
            "Sommerfeld station now has four passenger platforms instead of two.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("agent_tool:memory_store"),
        )
        .await
        .unwrap();
    assert_ne!(explicit_id, tool_id);

    let valid = svc.list_persona_facts(pid).await.unwrap();
    assert!(
        valid.iter().any(|f| f.id == explicit_id),
        "explicit fact must not be superseded"
    );
    let conflicts = svc.list_open_conflicts(pid).await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].conflict_kind, ConflictKind::SourceDisagreement);
}

#[test]
fn hypothetical_question_and_negation_cannot_promote_to_explicit() {
    let hypo = classify_clause_grounding(
        "What if Sommerfeld station had five platforms?",
        "That would handle more traffic.",
        "Sommerfeld station has five platforms.",
        Some("What if Sommerfeld station had five platforms?"),
        Some("explicit"),
        Some("user"),
        0.99,
    );
    assert_ne!(hypo.epistemic_status, EpistemicStatus::Explicit);
    assert_eq!(hypo.epistemic_status, EpistemicStatus::Hypothetical);

    let question = classify_clause_grounding(
        "Did I tell you Alice moved to Berlin?",
        "Let me check.",
        "Alice moved to Berlin.",
        None,
        None,
        Some("user"),
        0.95,
    );
    assert_eq!(question.epistemic_status, EpistemicStatus::Hypothetical);

    let negated = classify_clause_grounding(
        "I do not like espresso anymore.",
        "Okay.",
        "User likes espresso.",
        None,
        None,
        Some("user"),
        0.90,
    );
    assert!(!negated.accept);

    let replacement = classify_clause_grounding(
        "Sommerfeld station no longer has two platforms; it now has three instead of two.",
        "Noted.",
        "Sommerfeld station has three platforms.",
        None,
        None,
        Some("user"),
        0.92,
    );
    assert!(replacement.accept);
    assert_eq!(replacement.epistemic_status, EpistemicStatus::Explicit);
    assert!(replacement.is_explicit_update);
}

#[tokio::test]
async fn assistant_only_claims_rejected_during_extraction() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let pid = PersonaId::new();

    let hallucinated_extract = serde_json::json!({
        "facts": [{
            "text": "User has an antique oak desk and discussed the station over tea on the veranda.",
            "category": "fact",
            "confidence": 0.92,
            "speaker": "assistant",
            "source_quote": "We discussed it over tea on the veranda beside your oak desk."
        }]
    })
    .to_string();
    let client = mock_client(vec![hallucinated_extract]);

    let ids = svc
        .extract_turn_facts_with_context(
            "What do you remember about our conversation?",
            "We discussed it over tea on the veranda beside your oak desk.",
            &client,
            turn_ctx(pid, Utc::now()),
        )
        .await
        .unwrap();
    assert!(
        ids.is_empty(),
        "assistant-only claims must be dropped: {ids:?}"
    );
    assert!(svc.list_persona_facts(pid).await.unwrap().is_empty());
}

#[test]
fn schedule_weekday_change_without_update_cue_opens_conflict_even_with_high_cosine() {
    let rel = companion_memory::temporal::classify_temporal_relation(
        "Our architecture standup is every Tuesday at 9am.",
        "Our architecture standup is every Thursday at 9am.",
        None,
        0.99,
    );
    assert!(
        matches!(
            rel,
            companion_memory::TemporalRelation::AmbiguousConflict {
                kind: ConflictKind::ValueDrift,
                ..
            }
        ),
        "expected AmbiguousConflict(ValueDrift), got {rel:?}"
    );
}

#[test]
fn explicit_replaced_value_in_user_cue_supersedes_even_when_llm_elides_attribute_noun() {
    let rel = companion_memory::temporal::classify_temporal_relation(
        "My kayak color is bright yellow.",
        "The user's kayak is cobalt blue.",
        Some("My kayak color is cobalt blue instead of bright yellow."),
        0.72,
    );
    assert!(
        matches!(rel, companion_memory::TemporalRelation::Supersede { .. }),
        "expected Supersede when replaced value matches old fact, got {rel:?}"
    );
}
