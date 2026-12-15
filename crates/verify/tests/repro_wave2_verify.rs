//! Pre-fix Wave 2A reproduction tests for `ISS-012` (`companion-verify`).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use companion_core::{
    ConversationId, EngineConfig, EventBus, MessageId, MessageRecord, MessageRole, MessageStatus,
    VerifyConfig,
};
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use companion_memory::EngramMemoryService;
use companion_storage::{ChatRepository, Database};
use companion_verify::{VerificationPipeline, VerifyTurnRequest};
use engram::MemoryTier;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct VerifyMockState {
    step2_reply: String,
    step4_reply: String,
    step2_response_format: Arc<Mutex<Option<Value>>>,
    step4_response_format: Arc<Mutex<Option<Value>>>,
    step3_user_prompts: Arc<Mutex<Vec<String>>>,
}

async fn spawn_verify_mock(step2_reply: &str, step4_reply: &str) -> (SocketAddr, VerifyMockState) {
    let st = VerifyMockState {
        step2_reply: step2_reply.to_owned(),
        step4_reply: step4_reply.to_owned(),
        step2_response_format: Arc::new(Mutex::new(None)),
        step4_response_format: Arc::new(Mutex::new(None)),
        step3_user_prompts: Arc::new(Mutex::new(Vec::new())),
    };
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<VerifyMockState>, Json(body): Json<Value>| async move {
                    let sys = body["messages"][0]["content"].as_str().unwrap_or("");
                    let usr = body["messages"][1]["content"].as_str().unwrap_or("");
                    let rf = body.get("response_format").cloned();

                    let reply = if sys.contains("Extract up to") {
                        *st.step2_response_format.lock().unwrap() = rf;
                        st.step2_reply.clone()
                    } else if sys.contains("Answer the verification question using ONLY") {
                        st.step3_user_prompts.lock().unwrap().push(usr.to_owned());
                        "Independent evidence: Dreadnought serves on port 1337.".to_owned()
                    } else if sys.contains("Compare the Draft") {
                        *st.step4_response_format.lock().unwrap() = rf;
                        st.step4_reply.clone()
                    } else if sys.contains("Revise the draft") {
                        "Revised answer: port 1337.".to_owned()
                    } else {
                        "HALLUCINATED DRAFT: Dreadnought serves on port 9999.".to_owned()
                    };

                    Json(json!({
                        "choices": [{"message": {"role": "assistant", "content": reply}}]
                    }))
                },
            ),
        )
        .with_state(st.clone());

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, st)
}

async fn setup_mem() -> (companion_core::PersonaId, EngramMemoryService, EventBus) {
    let db = Database::open_in_memory().await.expect("db");
    let chat = ChatRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.expect("pid");
    let bus = EventBus::new(32);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    (pid, mem, bus)
}

fn base_req(pid: companion_core::PersonaId) -> VerifyTurnRequest {
    VerifyTurnRequest {
        persona_id: pid,
        message_id: MessageId::new(),
        model_id: Some("qwen3.5".to_owned()),
        prompt_messages: vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: "You are helpful.".to_owned(),
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: "What port?".to_owned(),
            },
        ],
        recent_history: Vec::new(),
        app_data_evidence: String::new(),
    }
}

#[tokio::test]
async fn repro_iss012_step4_fenced_json_must_not_silently_emit_zero_discrepancies() {
    let step2 = json!({"questions": ["What port does Dreadnought serve on?"]}).to_string();
    let step4 = "```JSON\n{\"discrepancies\":[{\"claim\":\"port 9999\",\"expected_from_evidence\":\"port 1337\",\"severity\":\"contradiction\",\"evidence_refs\":[\"engram\"]}]}\n```";
    let (addr, _st) = spawn_verify_mock(&step2, step4).await;
    let (pid, mem, bus) = setup_mem().await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let outcome = pipeline
        .verify_turn(base_req(pid), None, CancellationToken::new())
        .await
        .expect("outcome");

    assert!(
        outcome.report.was_revised && outcome.report.discrepancies.len() == 1,
        "fenced JSON in Step 4 silently collapsed to was_revised={}, discrepancies={}",
        outcome.report.was_revised,
        outcome.report.discrepancies.len()
    );
}

#[tokio::test]
async fn repro_iss012_step4_prose_non_json_must_not_emit_unrevised_hallucinated_draft() {
    let step2 = json!({"questions": ["What port does Dreadnought serve on?"]}).to_string();
    let step4 = "The draft contradicts the evidence because Dreadnought uses port 1337, not 9999.";
    let (addr, _st) = spawn_verify_mock(&step2, step4).await;
    let (pid, mem, bus) = setup_mem().await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let res = pipeline
        .verify_turn(base_req(pid), None, CancellationToken::new())
        .await;

    assert!(
        res.is_err(),
        "non-JSON prose in Step 4 silently returned Ok with unrevised hallucinated draft: {:?}",
        res.map(|o| (
            o.report.was_revised,
            o.report.discrepancies.len(),
            o.final_content
        ))
    );
}

#[tokio::test]
async fn repro_iss012_complete_step_omits_blocking_response_format_and_parses_json() {
    let step2 = json!({"questions": ["What port?"]}).to_string();
    let step4 = json!({"discrepancies": []}).to_string();
    let (addr, st) = spawn_verify_mock(&step2, &step4).await;
    let (pid, mem, bus) = setup_mem().await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    pipeline
        .verify_turn(base_req(pid), None, CancellationToken::new())
        .await
        .expect("outcome");

    let rf2 = st.step2_response_format.lock().unwrap().clone();
    let rf4 = st.step4_response_format.lock().unwrap().clone();
    assert!(
        rf2.is_none() && rf4.is_none(),
        "complete_step should omit response_format for Dreadnought GPU fast-path (step2={rf2:?}, step4={rf4:?})"
    );
}

#[tokio::test]
async fn repro_iss012_plan_questions_empty_array_skips_blind_fallback() {
    let step2 = json!({"questions": []}).to_string();
    let step4 = json!({"discrepancies": []}).to_string();
    let (addr, _st) = spawn_verify_mock(&step2, &step4).await;
    let (pid, mem, bus) = setup_mem().await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let outcome = pipeline
        .verify_turn(base_req(pid), None, CancellationToken::new())
        .await
        .expect("outcome");

    assert!(
        outcome.report.qa_items.is_empty(),
        "empty {{\"questions\":[]}} triggered blind fallback question: {:?}",
        outcome.report.qa_items
    );
}

#[tokio::test]
async fn repro_iss012_step3_reserves_slot_for_app_data_evidence_when_engram_full() {
    let step2 = json!({"questions": ["What is scheduled on my calendar today?"]}).to_string();
    let step4 = json!({"discrepancies": []}).to_string();
    let (addr, st) = spawn_verify_mock(&step2, &step4).await;
    let (pid, mem, bus) = setup_mem().await;

    for i in 0..5 {
        mem.store_fact(
            pid,
            &format!("Calendar background note {i} about scheduled tasks."),
            MemoryTier::Knowledge,
            Some("note"),
            Some(&format!("engram:note:{i}")),
        )
        .await
        .expect("store fact");
    }

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let mut req = base_req(pid);
    req.app_data_evidence = "Schedule: Dentist appointment at 15:00 UTC".to_owned();
    req.recent_history = vec![MessageRecord {
        id: MessageId::new(),
        conversation_id: ConversationId::new(),
        persona_id: pid,
        role: MessageRole::User,
        content: "Remember I also mentioned my dentist today.".to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    }];

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let outcome = pipeline
        .verify_turn(req, None, CancellationToken::new())
        .await
        .expect("outcome");

    let prompts = st.step3_user_prompts.lock().unwrap().clone();
    assert!(!prompts.is_empty());
    assert!(
        prompts[0].contains("Dentist appointment at 15:00 UTC"),
        "app_data_evidence was starved by Engram facts in Step 3: {}",
        prompts[0]
    );
    assert!(
        outcome.report.qa_items[0]
            .evidence_sources
            .iter()
            .any(|s| s == "app:operational_state"),
        "missing app:operational_state evidence source: {:?}",
        outcome.report.qa_items[0].evidence_sources
    );
}

#[tokio::test]
async fn accept_iss012_verify_draft_string_braces_step6_context_and_empty_guard() {
    let step2 =
        "Here is the plan:\n```json\n{\"questions\": [\"What is the config?\"]}\n```\nDone."
            .to_owned();
    let step4 = "Analysis:\n{\"discrepancies\":[{\"claim\":\"cfg {a: 1}\",\"expected_from_evidence\":\"cfg {a: 2}\",\"severity\":\"contradiction\",\"evidence_refs\":null}]}\nEnd.".to_owned();
    let (addr, _st) = spawn_verify_mock(&step2, &step4).await;
    let (pid, mem, bus) = setup_mem().await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let pipeline = VerificationPipeline::new(VerifyConfig::default(), client, mem, bus);
    let empty_err = pipeline
        .verify_draft(
            base_req(pid),
            "   ".to_owned(),
            None,
            CancellationToken::new(),
        )
        .await
        .expect_err("empty draft must be rejected");
    assert!(empty_err.to_string().contains("step1_draft"));

    let outcome = pipeline
        .verify_draft(
            base_req(pid),
            "External tool draft claiming cfg {a: 1}.".to_owned(),
            None,
            CancellationToken::new(),
        )
        .await
        .expect("verify_draft");
    assert!(outcome.report.was_revised);
    assert_eq!(outcome.report.discrepancies.len(), 1);
    assert_eq!(outcome.report.discrepancies[0].claim, "cfg {a: 1}");
}

#[tokio::test]
async fn accept_iss012_step1_empty_content_errors_and_higher_token_cap_used() {
    let observed_step1_cap = Arc::new(Mutex::new(None::<u64>));
    let observed_step6_sys = Arc::new(Mutex::new(None::<String>));
    let cap_c = Arc::clone(&observed_step1_cap);
    let sys6_c = Arc::clone(&observed_step6_sys);

    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let cap_c = Arc::clone(&cap_c);
            let sys6_c = Arc::clone(&sys6_c);
            async move {
                let sys = body["messages"][0]["content"].as_str().unwrap_or("");
                if sys.contains("Extract up to") {
                    Json(json!({"choices":[{"message":{"role":"assistant","content":json!({"questions":["Q1"]}).to_string()}}]}))
                } else if sys.contains("Answer the verification question") {
                    Json(json!({"choices":[{"message":{"role":"assistant","content":"Ans"}}]}))
                } else if sys.contains("Compare the Draft") {
                    Json(json!({"choices":[{"message":{"role":"assistant","content":json!({"discrepancies":[{"claim":"x","expected_from_evidence":"y","severity":"minor","evidence_refs":[]}]}).to_string()}}]}))
                } else if sys.contains("Revise the draft") {
                    *sys6_c.lock().unwrap() = Some(sys.to_owned());
                    Json(json!({"choices":[{"message":{"role":"assistant","content":"Final revised"}}]}))
                } else {
                    *cap_c.lock().unwrap() = body.get("max_completion_tokens").and_then(Value::as_u64);
                    Json(json!({"choices":[{"message":{"role":"assistant","reasoning_content":"ran out of tokens","content":""}}]}))
                }
            }
        }),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (pid, mem, bus) = setup_mem().await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");
    let pipeline =
        VerificationPipeline::new(VerifyConfig::default(), client, mem.clone(), bus.clone());

    let err = pipeline
        .verify_turn(base_req(pid), None, CancellationToken::new())
        .await
        .expect_err("empty step1 content must error");
    assert!(err.to_string().contains("empty visible content"));
    assert!(observed_step1_cap.lock().unwrap().unwrap_or(0) >= 2048);

    let out = pipeline
        .verify_draft(
            base_req(pid),
            "Draft claim x".to_owned(),
            None,
            CancellationToken::new(),
        )
        .await
        .expect("verify_draft");
    assert!(out.report.was_revised);
    let sys6 = observed_step6_sys
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_default();
    assert!(sys6.contains("Revise the draft") && sys6.contains("You are helpful."));
}
