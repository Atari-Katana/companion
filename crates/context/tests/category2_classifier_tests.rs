//! Category 2 integration tests for dynamic context budgeting, custom token estimators,
//! and Dreadnought semantic classification (`classify_with_dreadnought_async`).

use std::sync::{Arc, Mutex};

use chrono::Utc;
use companion_context::{
    ContextAssembler, ContextBudgetConfig, ContextInputs, PersistenceCategory,
    PersistenceClassifier, PersistenceTarget, classify_with_dreadnought_async,
};
use companion_core::{
    ConversationId, EngineConfig, EventBus, MessageId, MessageRecord, MessageRole, MessageStatus,
    PersonaId,
};
use companion_engine::DreadnoughtClient;
use companion_memory::EngramMemoryService;
use companion_storage::Database;
use engram::TokenEstimator;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct StrictOneCharEstimator;

impl TokenEstimator for StrictOneCharEstimator {
    fn estimate(&self, text: &str) -> usize {
        text.chars().count()
    }
}

async fn spawn_mock_dreadnought(
    response_content: Option<String>,
) -> (String, Arc<Mutex<Option<serde_json::Value>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock tcp listener");
    let addr = listener.local_addr().expect("mock local addr");
    let captured = Arc::new(Mutex::new(None));
    let captured_c = Arc::clone(&captured);

    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];
            let mut header_end = None;
            let mut content_len = 0_usize;

            loop {
                let n = match stream.read(&mut tmp).await {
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

            if let Some(content) = response_content {
                let body = serde_json::json!({
                    "id": "chatcmpl-cat2",
                    "model": "mock-model",
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": content
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 12, "completion_tokens": 8 }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        }
    });

    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn with_max_context_tokens_clamps_and_scales_completion_reserve() {
    let base = ContextAssembler::new(ContextBudgetConfig::default());

    let low = base.with_max_context_tokens(100);
    assert_eq!(low.config().max_context_tokens, 512);
    assert_eq!(low.config().completion_reserve_tokens, 128);

    let high = base.with_max_context_tokens(500_000);
    assert_eq!(high.config().max_context_tokens, 131_072);
    assert_eq!(high.config().completion_reserve_tokens, 1024);

    let small = base.with_max_context_tokens(1024);
    assert_eq!(small.config().max_context_tokens, 1024);
    assert_eq!(small.config().completion_reserve_tokens, 256);
    let prompt_budget =
        small.config().max_context_tokens - small.config().completion_reserve_tokens;
    assert!(prompt_budget >= 512);

    let db = Database::open_in_memory().await.expect("open db");
    let mem = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open mem");
    let big_system = "word ".repeat(500);
    let assembled = small.assemble(
        &ContextInputs {
            persona_system_prompt: &big_system,
            emotion_prose: "",
            operational_signals: "",
            operational_schedule: "",
            recalled_facts: &[],
            evidence_bundle: None,
            history: &[],
        },
        &mem,
    );
    assert!(assembled.estimated_tokens >= 512);
    assert!(assembled.estimated_tokens <= prompt_budget);
}

#[tokio::test]
async fn assemble_with_estimator_packs_fewer_turns_under_stricter_estimator() {
    let db = Database::open_in_memory().await.expect("open db");
    let mem = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open mem");

    let cid = ConversationId::new();
    let pid = PersonaId::new();
    let history: Vec<MessageRecord> = (0..6)
        .map(|idx| MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: pid,
            role: if idx % 2 == 0 {
                MessageRole::User
            } else {
                MessageRole::Assistant
            },
            content: format!("Turn {idx}: {}", "context_token ".repeat(8)),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: Utc::now(),
        })
        .collect();

    let asm = ContextAssembler::new(ContextBudgetConfig {
        max_context_tokens: 800,
        completion_reserve_tokens: 200,
        ..Default::default()
    });
    let inputs = ContextInputs {
        persona_system_prompt: "You are a concise assistant.",
        emotion_prose: "Calm.",
        operational_signals: "",
        operational_schedule: "",
        recalled_facts: &[],
        evidence_bundle: None,
        history: &history,
    };

    let char_packed = asm.assemble(&inputs, &mem);
    let strict_packed = asm.assemble_with_estimator(&inputs, &mem, &StrictOneCharEstimator);

    assert!(strict_packed.retained_history_turns < char_packed.retained_history_turns);
    assert!(strict_packed.estimated_tokens <= 600);
    let recomputed: usize = strict_packed
        .messages
        .iter()
        .map(|m| StrictOneCharEstimator.estimate(&m.content) + 4)
        .sum();
    assert_eq!(strict_packed.estimated_tokens, recomputed);
}

#[tokio::test]
async fn classify_with_dreadnought_async_skips_short_turns_without_http() {
    let clf = PersistenceClassifier;
    let short = "thanks a lot";
    let initial = clf.classify(short);

    let (url, captured) = spawn_mock_dreadnought(Some(
        "{\"category\":\"long_term_semantic\",\"confidence\":0.99}".to_owned(),
    ))
    .await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        ..Default::default()
    })
    .expect("client");

    let out = classify_with_dreadnought_async(&client, None, short, initial.clone()).await;
    assert_eq!(out, initial);
    assert!(
        captured.lock().expect("capture lock").is_none(),
        "short < 4 word turn must skip HTTP call"
    );
}

#[tokio::test]
async fn classify_with_dreadnought_async_overrides_confident_tier1_and_omits_response_format() {
    let clf = PersistenceClassifier;
    let text = "My name is Alice and I prefer concise replies.";
    let initial = clf.classify(text);
    assert!(!initial.uncertain);
    assert_eq!(initial.category, PersistenceCategory::LongTermSemantic);

    let (url, captured) = spawn_mock_dreadnought(Some(
        "```json\n{\"category\":\"episodic_memory\",\"confidence\":0.93}\n```".to_owned(),
    ))
    .await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        model_id: Some("qwen3-mock".to_owned()),
        ..Default::default()
    })
    .expect("client");

    let out = classify_with_dreadnought_async(&client, None, text, initial).await;
    let req_json = captured
        .lock()
        .expect("capture lock")
        .clone()
        .expect("captured request JSON");

    assert!(
        req_json.get("response_format").is_none(),
        "request must omit response_format: {req_json}"
    );
    let stops = req_json["stop"].as_array().expect("stop array");
    assert!(!stops.is_empty());
    assert_eq!(out.category, PersistenceCategory::EpisodicMemory);
    assert_eq!(out.target, PersistenceTarget::EngramDurable);
    assert_eq!(out.rationale, "dreadnought semantic classification");
    assert!(!out.uncertain);
}

#[tokio::test]
async fn classify_with_dreadnought_async_falls_back_on_offline_or_non_json() {
    let clf = PersistenceClassifier;
    let text = "Please evaluate this architecture for long term maintainability.";
    let initial = clf.classify(text);

    // Non-JSON response fallback
    let (url, _captured) = spawn_mock_dreadnought(Some("not valid json at all".to_owned())).await;
    let bad_json_client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        ..Default::default()
    })
    .expect("client");
    let out_bad_json =
        classify_with_dreadnought_async(&bad_json_client, None, text, initial.clone()).await;
    assert_eq!(out_bad_json, initial);

    // Unreachable server fallback (bind ephemeral port and drop listener immediately)
    let dead_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let dead_addr = dead_listener.local_addr().expect("addr");
    drop(dead_listener);

    let offline_client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{dead_addr}"),
        ..Default::default()
    })
    .expect("client");
    let out_offline =
        classify_with_dreadnought_async(&offline_client, None, text, initial.clone()).await;
    assert_eq!(out_offline, initial);
}
