//! Wave 2 MGI Chain of Verification tests: blind isolation, unsupported recollection, history, and failure reporting.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use companion_core::{
    AuthorityTier, ClaimVerificationOutcome, ConfidenceSource, EngineConfig, EpistemicStatus,
    EventBus, ExtractionMethod, MemoryProvenanceRecord, MessageId, MessageRecord, MessageRole,
    MessageStatus, TemporalValidityKind, VerificationReport, VerificationStatus, VerifyConfig,
};
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use companion_memory::EngramMemoryService;
use companion_storage::{ChatRepository, Database, VerifyRepository};
use companion_verify::{VerificationPipeline, VerifyTurnRequest, needs_memory_grounding};
use engram::{FactId, MemoryTier};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct VerifyMockState {
    draft_reply: String,
    step3_reply: String,
    step4_reply: String,
    step6_reply: String,
    step3_prompts: Arc<Mutex<Vec<String>>>,
}

async fn spawn_mgi_verify_mock(st: VerifyMockState) -> SocketAddr {
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(st): State<VerifyMockState>, Json(body): Json<Value>| async move {
                let sys = body["messages"][0]["content"].as_str().unwrap_or("");
                let usr = body["messages"][1]["content"].as_str().unwrap_or("");
                let reply = if sys.contains("Extract up to") {
                    json!({"questions": ["What did evidence previously establish about Sommerfeld?"]}).to_string()
                } else if sys.contains("Answer the verification question using ONLY") {
                    st.step3_prompts.lock().unwrap().push(usr.to_owned());
                    st.step3_reply.clone()
                } else if sys.contains("Compare the Draft") {
                    st.step4_reply.clone()
                } else if sys.contains("Revise the draft") {
                    st.step6_reply.clone()
                } else {
                    st.draft_reply.clone()
                };
                Json(json!({ "choices": [{"message": {"role": "assistant", "content": reply}}] }))
            }),
        )
        .with_state(st);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

#[tokio::test]
async fn unsupported_recollection_flagged_and_revised_without_draft_leak() {
    let st = VerifyMockState {
        draft_reply: "SECRET_DRAFT: We discussed Sommerfeld over tea on the veranda.".into(),
        step3_reply: "Insufficient evidence to confirm any veranda discussion.".into(),
        // Even if LLM cross-check misses the hallucination, MGI grounding guard catches it.
        step4_reply: json!({"discrepancies": []}).to_string(),
        step6_reply: "I do not have enough evidence to confirm those details.".into(),
        step3_prompts: Arc::new(Mutex::new(Vec::new())),
    };
    let addr = spawn_mgi_verify_mock(st.clone()).await;
    let db = Database::open_in_memory().await.unwrap();
    let chat = ChatRepository::new(db.clone());
    let verify_repo = VerifyRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.unwrap();
    let cid = chat.create_conversation(pid, "t").await.unwrap().id;
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone()).await.unwrap();

    // Unverified historical assistant speculation in recent_history must NEVER enter Step 3.
    let hist = vec![MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role: MessageRole::Assistant,
        content: "ASST_SPECULATION_VERANDA_TEA".into(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    }];

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .unwrap();
    let pipe = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let msg_id = MessageId::new();
    chat.insert_message(&MessageRecord {
        id: msg_id,
        conversation_id: cid,
        persona_id: pid,
        role: MessageRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    })
    .await
    .unwrap();

    let out = pipe
        .verify_turn(
            VerifyTurnRequest {
                persona_id: pid,
                message_id: msg_id,
                model_id: None,
                prompt_messages: vec![ChatPromptMessage {
                    role: "user".into(),
                    content: "Do you remember what we decided about Sommerfeld?".into(),
                }],
                recent_history: hist,
                app_data_evidence: String::new(),
            },
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let step3 = st.step3_prompts.lock().unwrap().clone();
    assert!(!step3.is_empty());
    assert!(!step3[0].contains("SECRET_DRAFT"));
    assert!(!step3[0].contains("ASST_SPECULATION_VERANDA_TEA"));
    assert!(out.report.was_revised);
    assert_eq!(out.report.status, VerificationStatus::Completed);
    assert_eq!(
        out.report.claim_verdicts[0].outcome,
        ClaimVerificationOutcome::Unsupported
    );

    verify_repo.save_report(&out.report).await.unwrap();
    let loaded = verify_repo.get_report(msg_id).await.unwrap().unwrap();
    assert_eq!(loaded.status, VerificationStatus::Completed);
    assert_eq!(loaded.claim_verdicts.len(), 1);
}

#[tokio::test]
async fn historical_only_evidence_and_failed_report_persistence_work() {
    let st = VerifyMockState {
        draft_reply: "Sommerfeld station currently has two platforms.".into(),
        step3_reply: "Historical record shows two platforms previously existed.".into(),
        step4_reply: json!({
            "discrepancies": [{
                "claim": "currently has two platforms",
                "expected_from_evidence": "two platforms is historical / superseded",
                "severity": "contradiction",
                "evidence_refs": ["historical:user:t1"]
            }]
        })
        .to_string(),
        step6_reply: "Historical record noted two platforms previously; three are now current."
            .into(),
        step3_prompts: Arc::new(Mutex::new(Vec::new())),
    };
    let addr = spawn_mgi_verify_mock(st.clone()).await;
    let db = Database::open_in_memory().await.unwrap();
    let chat = ChatRepository::new(db.clone());
    let verify_repo = VerifyRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.unwrap();
    let cid = chat.create_conversation(pid, "h").await.unwrap().id;
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone()).await.unwrap();
    let now = Utc::now();

    let prov = MemoryProvenanceRecord {
        schema_version: 1,
        fact_id: FactId::nil(),
        epistemic_status: EpistemicStatus::Explicit,
        authority_tier: AuthorityTier::UserExplicit,
        confidence: Some(0.95),
        base_confidence: 0.95,
        confidence_source: ConfidenceSource::UserExplicit,
        source_conversation_id: None,
        source_message_id: None,
        source_persona_id: Some(pid),
        source_timestamp: Some(now),
        source_quote_or_ref: Some("Sommerfeld had two platforms".into()),
        extracted_at: now,
        extraction_method: ExtractionMethod::DirectUserStatement,
        supporting_evidence_ids: vec!["msg:1".into()],
        legacy_unverified: false,
        temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
        summarized_at: None,
        last_decayed_at: None,
        invalidation_reason: None,
    };
    mem.store_fact_with_provenance(
        pid,
        "Sommerfeld station currently has two passenger platforms.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:t1"),
        prov.clone(),
    )
    .await
    .unwrap();
    mem.store_fact_with_provenance(
        pid,
        "Sommerfeld station now has three passenger platforms instead of two.",
        MemoryTier::Knowledge,
        Some("fact"),
        Some("user:t2"),
        prov,
    )
    .await
    .unwrap();

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .unwrap();
    let pipe = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let msg_id = MessageId::new();
    chat.insert_message(&MessageRecord {
        id: msg_id,
        conversation_id: cid,
        persona_id: pid,
        role: MessageRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: now,
    })
    .await
    .unwrap();

    let out = pipe
        .verify_turn(
            VerifyTurnRequest {
                persona_id: pid,
                message_id: msg_id,
                model_id: None,
                prompt_messages: vec![ChatPromptMessage {
                    role: "user".into(),
                    content: "How many platforms did Sommerfeld previously have?".into(),
                }],
                recent_history: Vec::new(),
                app_data_evidence: String::new(),
            },
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(
        out.report.claim_verdicts[0].outcome,
        ClaimVerificationOutcome::HistoricalNotCurrent
    );
    assert!(needs_memory_grounding(
        "What did I tell you about Alice?",
        ""
    ));

    // Verify FailedSafeQualified round-trip persistence.
    let failed = VerificationReport {
        message_id: msg_id,
        qa_items: Vec::new(),
        discrepancies: Vec::new(),
        was_revised: false,
        status: VerificationStatus::FailedSafeQualified,
        claim_verdicts: Vec::new(),
        created_at: now,
    };
    verify_repo.save_report(&failed).await.unwrap();
    let loaded = verify_repo.get_report(msg_id).await.unwrap().unwrap();
    assert_eq!(loaded.status, VerificationStatus::FailedSafeQualified);
}

#[tokio::test]
async fn step3_filters_unverified_tool_claims_and_maps_discrepancies_per_question() {
    use companion_core::PersonaId;
    use companion_memory::RecallBundle;
    use companion_verify::memory_grounding::{
        apply_memory_grounding_checks, bundle_to_evidence_pairs,
    };

    let db = Database::open_in_memory().await.unwrap();
    let mem = EngramMemoryService::open(&db, EventBus::new(16))
        .await
        .unwrap();
    let pid = PersonaId::new();

    // Seed an AgentToolAsserted (Inferred) fact and verify Step 3 excludes it.
    let _tool_id = mem
        .store_fact(
            pid,
            "Workshop boiler max rating is 900 PSI.",
            MemoryTier::Conversation,
            Some("fact"),
            Some("agent_tool:memory_store"),
        )
        .await
        .unwrap();
    let _exp_id = mem
        .store_fact(
            pid,
            "Workshop bench lathe is South Bend.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("turn:c1:msg:m1"),
        )
        .await
        .unwrap();

    let bun: RecallBundle = mem
        .recall_evidence_for_verify(pid, "workshop boiler lathe", 8, false)
        .await
        .unwrap();
    let pairs = bundle_to_evidence_pairs(&bun, 8);
    assert!(
        pairs.iter().any(|(s, _)| s.contains("South Bend")),
        "explicit evidence should be kept: {pairs:?}"
    );
    assert!(
        !pairs.iter().any(|(s, _)| s.contains("900 PSI")),
        "unverified agent_tool assertion must NOT enter Step 3 evidence: {pairs:?}"
    );

    // Multi-question verdict mapping must NOT clone discrepancies[0] onto Q1.
    let qas = vec![
        companion_core::VerificationQa {
            question: "What lathe is in the workshop?".into(),
            evidence_snippets: vec![
                "[explicit | recorded 2026-12-17] Workshop bench lathe is South Bend.".into(),
            ],
            evidence_sources: vec!["turn:c1:msg:m1".into()],
            independent_answer: "The lathe is a South Bend.".into(),
        },
        companion_core::VerificationQa {
            question: "Which city did the user move to?".into(),
            evidence_snippets: vec![
                "[explicit | recorded 2026-12-17] User lives in Portland.".into(),
            ],
            evidence_sources: vec!["turn:c2:msg:m2".into()],
            independent_answer: "Portland.".into(),
        },
    ];
    let mut discs = vec![companion_core::VerificationDiscrepancy {
        claim: "Moved to Seattle".into(),
        expected_from_evidence: "Portland".into(),
        severity: companion_core::DiscrepancySeverity::Contradiction,
        evidence_refs: vec!["turn:c2:msg:m2".into()],
    }];
    let verdicts = apply_memory_grounding_checks(
        "check workshop lathe and city",
        "lathe is South Bend and lives in Seattle",
        &qas,
        &mut discs,
    );
    assert_eq!(verdicts.len(), 2);
    assert_eq!(verdicts[0].outcome, ClaimVerificationOutcome::Supported);
    assert_eq!(verdicts[1].outcome, ClaimVerificationOutcome::Contradicted);
}
