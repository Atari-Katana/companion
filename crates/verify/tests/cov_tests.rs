//! Integration tests verifying blind evidence checking, discrepancy revision, and draft isolation.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use dreadnought_core::{
    DiscrepancySeverity, EngineConfig, EventBus, MessageId, VerifyConfig, VerifyStage,
};
use dreadnought_engine::{ChatPromptMessage, DreadnoughtClient};
use dreadnought_memory::EngramMemoryService;
use dreadnought_storage::{ChatRepository, Database};
use dreadnought_verify::{VerificationPipeline, VerifyTurnRequest};
use engram::MemoryTier;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
struct CovServerState {
    step3_saw_draft_marker: Arc<Mutex<bool>>,
}

async fn spawn_cov_contract_server(st: CovServerState) -> SocketAddr {
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<CovServerState>, Json(body): Json<Value>| async move {
                    let sys = body["messages"][0]["content"].as_str().unwrap_or("");
                    let usr = body["messages"][1]["content"].as_str().unwrap_or("");

                    let reply = if sys.contains("Extract up to") {
                        json!({"questions": ["What port does Dreadnought serve on?"]}).to_string()
                    } else if sys.contains("Answer the verification question using ONLY") {
                        if usr.contains("HALLUCINATED_DRAFT_SECRET_MARKER") {
                            *st.step3_saw_draft_marker.lock().unwrap() = true;
                        }
                        "According to stored evidence, Dreadnought serves on port 1337.".to_owned()
                    } else if sys.contains("Compare the Draft") {
                        json!({
                            "discrepancies": [{
                                "claim": "Dreadnought serves on port 9999",
                                "expected_from_evidence": "Dreadnought serves on port 1337",
                                "severity": "contradiction",
                                "evidence_refs": ["library:ports.md#chunk:0"]
                            }]
                        })
                        .to_string()
                    } else if sys.contains("Revise the draft") {
                        "Verified answer: Dreadnought serves on port 1337.".to_owned()
                    } else {
                        "HALLUCINATED_DRAFT_SECRET_MARKER: Dreadnought serves on port 9999."
                            .to_owned()
                    };

                    Json(json!({
                        "choices": [{"message": {"role": "assistant", "content": reply}}]
                    }))
                },
            ),
        )
        .with_state(st);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

#[tokio::test]
async fn cov_isolates_draft_from_verifier_and_revises_contradictions() {
    let st = CovServerState::default();
    let addr = spawn_cov_contract_server(st.clone()).await;

    let db = Database::open_in_memory().await.expect("db");
    let chat = ChatRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.expect("pid");
    let bus = EventBus::new(32);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");

    mem.store_fact(
        pid,
        "Dreadnought serves local OpenAI endpoints on port 1337.",
        MemoryTier::Knowledge,
        Some("library"),
        Some("library:ports.md#chunk:0"),
    )
    .await
    .expect("store fact");

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let (stage_tx, mut stage_rx) = mpsc::channel(16);

    let outcome = pipeline
        .verify_turn(
            VerifyTurnRequest {
                persona_id: pid,
                message_id: MessageId::new(),
                model_id: Some("Qwen3.5-9B-nvfp4".to_owned()),
                prompt_messages: vec![
                    ChatPromptMessage {
                        role: "system".to_owned(),
                        content: "You are a helpful assistant.".to_owned(),
                    },
                    ChatPromptMessage {
                        role: "user".to_owned(),
                        content: "What port does Dreadnought use?".to_owned(),
                    },
                ],
                recent_history: Vec::new(),
                app_data_evidence: String::new(),
            },
            Some(stage_tx),
            CancellationToken::new(),
        )
        .await
        .expect("cov outcome");

    assert!(!*st.step3_saw_draft_marker.lock().unwrap());
    assert!(outcome.report.was_revised);
    assert_eq!(outcome.report.discrepancies.len(), 1);
    assert_eq!(
        outcome.report.discrepancies[0].severity,
        DiscrepancySeverity::Contradiction
    );
    assert!(outcome.final_content.contains("1337"));
    assert!(!outcome.final_content.contains("9999"));
    assert!(
        !outcome
            .final_content
            .contains("HALLUCINATED_DRAFT_SECRET_MARKER")
    );

    let mut stages = Vec::new();
    while let Ok(s) = stage_rx.try_recv() {
        stages.push(s);
    }
    assert!(matches!(stages.first(), Some(VerifyStage::Drafting)));
    assert!(matches!(stages.last(), Some(VerifyStage::Completed)));
}
