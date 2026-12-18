//! Pre-fix reproduction tests for Wave 2B (`ISS-016` & `ISS-017` in `companion-context`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use companion_context::{
    ContextAssembler, ContextBudgetConfig, ContextInputs, PersistenceCategory,
    PersistenceClassifier, disambiguate_with_dreadnought,
};
use companion_core::{
    ConversationId, EngineConfig, EventBus, MessageId, MessageRecord, MessageRole, MessageStatus,
    PersonaId,
};
use companion_engine::DreadnoughtClient;
use companion_memory::EngramMemoryService;
use companion_storage::Database;

fn spawn_capture_http_json(content: String) -> (String, Arc<Mutex<Option<serde_json::Value>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock listener");
    let addr = listener.local_addr().expect("local addr");
    let captured = Arc::new(Mutex::new(None));
    let captured_c = Arc::clone(&captured);

    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];
            let mut header_end = None;
            let mut content_len = 0_usize;

            loop {
                let n = match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let hdr = String::from_utf8_lossy(&buf[..pos]);
                    for line in hdr.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse::<usize>().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    let req_body = &buf[end..end + content_len];
                    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(req_body) {
                        *captured_c.lock().expect("capture lock") = Some(val);
                    }
                    break;
                }
            }

            let body = serde_json::json!({
                "id": "chatcmpl-ctx",
                "model": "mock-model",
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": content
                    },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 10 }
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

    (format!("http://{addr}"), captured)
}

#[test]
fn repro_iss016_classifier_marks_unmatched_12plus_word_biographical_turn_uncertain() {
    let clf = PersistenceClassifier;
    let bio = "I grew up near the northern coast and studied marine acoustics at university.";
    let decision = clf.classify(bio);

    assert!(
        decision.uncertain || decision.category == PersistenceCategory::LongTermSemantic,
        "13-word biographical sentence classified as {:?} with uncertain={} (confidence={})",
        decision.category,
        decision.uncertain,
        decision.confidence
    );
}

#[tokio::test]
async fn repro_iss017_context_assembler_enforces_budget_and_skips_error_messages() {
    let db = Database::open_in_memory().await.expect("open db");
    let mem = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open mem");

    let cid = ConversationId::new();
    let pid = PersonaId::new();
    let history = vec![
        MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: pid,
            role: MessageRole::Assistant,
            content: "ERR_LEAK_SHOULD_NOT_BE_INJECTED".to_owned(),
            reasoning_content: None,
            status: MessageStatus::Error,
            token_count: None,
            created_at: Utc::now(),
        },
        MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: pid,
            role: MessageRole::User,
            content: "Valid latest user question".to_owned(),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: Utc::now(),
        },
    ];

    let max_context = 1000_usize;
    let reserve = 200_usize;
    let hard_budget = max_context - reserve;
    let asm = ContextAssembler::new(ContextBudgetConfig {
        max_context_tokens: max_context,
        completion_reserve_tokens: reserve,
        ..Default::default()
    });

    let huge_system = "System directive word ".repeat(300);
    let assembled = asm.assemble(
        &ContextInputs {
            persona_system_prompt: &huge_system,
            emotion_prose: "Calm and steady.",
            operational_signals: "",
            operational_schedule: "",
            recalled_facts: &[],
            evidence_bundle: None,
            history: &history,
        },
        &mem,
    );

    assert!(
        assembled.estimated_tokens <= hard_budget,
        "ContextAssembler exceeded budget: estimated_tokens={} > hard_budget={}",
        assembled.estimated_tokens,
        hard_budget
    );
    assert!(
        assembled
            .messages
            .iter()
            .all(|m| !m.content.contains("ERR_LEAK_SHOULD_NOT_BE_INJECTED")),
        "ContextAssembler injected a MessageStatus::Error message into prompt history"
    );
}

#[tokio::test]
async fn repro_iss016_disambiguate_fast_path_and_parses_uppercase_json_fence() {
    let clf = PersistenceClassifier;
    let initial = clf.classify("Explain Vulkan swapchains.");
    assert!(initial.uncertain);

    let (url, captured) = spawn_capture_http_json(
        "```JSON\n{\"category\":\"long_term_semantic\",\"confidence\":0.91}\n```".to_owned(),
    );
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        ..Default::default()
    })
    .expect("client");

    let refined =
        disambiguate_with_dreadnought(&client, None, "Explain Vulkan swapchains.", initial).await;

    let req_json = captured
        .lock()
        .expect("capture lock")
        .clone()
        .expect("captured ChatRequest JSON");
    assert!(
        req_json.get("response_format").is_none(),
        "disambiguate_with_dreadnought must omit response_format to stay on Dreadnought GPU fast-path: {req_json}"
    );
    let stops = req_json["stop"].as_array().expect("stop array");
    assert!(stops.iter().any(|v| v.as_str() == Some("<|im_end|>")));
    assert_eq!(
        refined.category,
        PersistenceCategory::LongTermSemantic,
        "disambiguate_with_dreadnought failed to parse uppercase ```JSON fence (got {:?})",
        refined.category
    );
}

#[test]
fn accept_iss016_personal_preference_with_operational_substring_classifies_semantic() {
    let clf = PersistenceClassifier;
    let d = clf.classify("I prefer quiet hours after 9pm when I am reading.");
    assert_eq!(d.category, PersistenceCategory::LongTermSemantic);
    assert!(!d.uncertain);
}

#[tokio::test]
async fn accept_iss017_small_budget_empty_system_and_oversized_latest_turn_truncation() {
    let db = Database::open_in_memory().await.expect("open db");
    let mem = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open mem");
    let cid = ConversationId::new();
    let pid = PersonaId::new();

    let oversized_msg = MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role: MessageRole::User,
        content: "Latest detailed question token ".repeat(200),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    };

    // Small budget (max_context=300, reserve=100 => 200) must not be overridden to 512,
    // empty system prompt must be omitted, and oversized latest turn truncated cleanly.
    let asm = ContextAssembler::new(ContextBudgetConfig {
        max_context_tokens: 300,
        completion_reserve_tokens: 100,
        ..Default::default()
    });
    let assembled = asm.assemble(
        &ContextInputs {
            persona_system_prompt: "   ",
            emotion_prose: "",
            operational_signals: "",
            operational_schedule: "",
            recalled_facts: &[],
            evidence_bundle: None,
            history: &[oversized_msg],
        },
        &mem,
    );
    assert!(assembled.estimated_tokens <= 200);
    assert_eq!(assembled.retained_history_turns, 1);
    assert_eq!(assembled.messages.len(), 1);
    assert_eq!(assembled.messages[0].role, "user");
    assert!(assembled.messages[0].content.ends_with("..."));

    // Tiny budget <= 4 returns an empty prompt with 0 tokens.
    let tiny = ContextAssembler::new(ContextBudgetConfig {
        max_context_tokens: 104,
        completion_reserve_tokens: 100,
        ..Default::default()
    })
    .assemble(
        &ContextInputs {
            persona_system_prompt: "System",
            emotion_prose: "",
            operational_signals: "",
            operational_schedule: "",
            recalled_facts: &[],
            evidence_bundle: None,
            history: &[],
        },
        &mem,
    );
    assert!(tiny.messages.is_empty());
    assert_eq!(tiny.estimated_tokens, 0);
}
