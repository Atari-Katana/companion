//! Shared deterministic mock-Dreadnought Axum server and test helpers for chat remediation E2E tests.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use companion_core::{ConversationId, EngineHealthState, MessageId, MessageStatus};
use companion_ui::UiEvent;
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[derive(Clone, Default)]
pub struct MockServerState {
    pub captured_wire: Arc<Mutex<Vec<Value>>>,
    pub agent_step: Arc<AtomicUsize>,
    pub cov_draft_seen_in_blind: Arc<AtomicBool>,
    pub appraisal_delay_ms: Arc<AtomicUsize>,
}

pub async fn spawn_mock_dreadnought(st: MockServerState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B"}]})) }),
        )
        .route("/v1/chat/completions", post(handle_chat_completions))
        .with_state(st);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

async fn handle_chat_completions(
    State(st): State<MockServerState>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    let sys = body["messages"][0]["content"].as_str().unwrap_or("");
    let usr = body["messages"]
        .as_array()
        .and_then(|a| a.last())
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .to_owned();
    let usr = usr.as_str();
    let stream = body["stream"].as_bool().unwrap_or(false);
    let has_tools = body
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());

    if !stream && sys.contains("subtle emotional shift") {
        let delay = st.appraisal_delay_ms.load(Ordering::Acquire) as u64;
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        return Json(json!({
            "choices": [{"message": {"role": "assistant", "content": r#"{"d_pleasure": 0.25, "d_arousal": 0.1, "d_dominance": 0.05, "direction_tag": "user_directed", "has_memory_cue": true}"#}}]
        }))
        .into_response();
    }

    if !stream
        && !has_tools
        && !sys.contains("Extract up to")
        && !sys.contains("Answer the verification")
        && !sys.contains("Compare the Draft")
        && !sys.contains("Revise the draft")
        && !sys.contains("factual extractor")
        && usr != "cov_slow"
        && usr != "cov_ok"
    {
        return Json(json!({
            "choices": [{"message": {"role": "assistant", "content": r#"{"facts": [{"text": "User works on local Rust engine", "category": "long_term_semantic"}]}"#}}]
        }))
        .into_response();
    }

    if stream {
        return handle_sse_stream(st, body, usr);
    }

    if has_tools {
        if usr == "agent_slow_cancel" {
            tokio::time::sleep(Duration::from_millis(600)).await;
            return Json(json!({
                "choices": [{"message": {"role": "assistant", "content": "SHOULD_NOT_COMPLETE"}, "finish_reason": "stop"}]
            }))
            .into_response();
        }
        let step = st.agent_step.fetch_add(1, Ordering::SeqCst);
        if step == 0 {
            return Json(json!({
                "id": "ag1", "model": "Qwen3.5-9B",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "", "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "task_create", "arguments": "{\"title\":\"Remediation Task\",\"priority\":\"high\"}"}}]}, "finish_reason": "tool_calls"}]
            }))
            .into_response();
        }
        return Json(json!({
            "id": "ag2", "model": "Qwen3.5-9B",
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "Created Remediation Task."}, "finish_reason": "stop"}]
        }))
        .into_response();
    }

    if sys.contains("Extract up to") {
        if usr.contains("DRAFT_SLOW_COV") {
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        return Json(json!({"choices":[{"message":{"role":"assistant","content":r#"{"questions":["Check claim?"]}"#}}]})).into_response();
    }
    if sys.contains("Answer the verification question using ONLY") {
        if usr.contains("DRAFT_SECRET") {
            st.cov_draft_seen_in_blind.store(true, Ordering::Release);
        }
        return Json(json!({"choices":[{"message":{"role":"assistant","content":"Independent fact: verified."}}]})).into_response();
    }
    if sys.contains("Compare the Draft") {
        return Json(json!({"choices":[{"message":{"role":"assistant","content":r#"{"discrepancies":[{"claim":"draft","expected_from_evidence":"verified","severity":"contradiction","evidence_refs":["mem"]}]}"#}}]})).into_response();
    }
    if sys.contains("Revise the draft") {
        return Json(
            json!({"choices":[{"message":{"role":"assistant","content":"CoV Final Verified."}}]}),
        )
        .into_response();
    }
    let draft = if usr == "cov_slow" {
        "DRAFT_SLOW_COV"
    } else {
        "DRAFT_SECRET"
    };
    Json(json!({"choices":[{"message":{"role":"assistant","content":draft}}]})).into_response()
}

fn handle_sse_stream(st: MockServerState, body: Value, usr: &str) -> axum::response::Response {
    st.captured_wire.lock().unwrap().push(body);
    if usr == "engine_503" {
        return (StatusCode::SERVICE_UNAVAILABLE, "engine overloaded").into_response();
    }
    if usr == "eof_now" {
        let ev = Event::default().data(
            json!({"choices":[{"index":0,"delta":{"content":"partial before drop"},"finish_reason":null}]})
                .to_string(),
        );
        return Sse::new(futures::stream::once(async move { Ok::<_, Infallible>(ev) }).boxed())
            .into_response();
    }
    if usr == "long_stream" || usr == "slow_replace_base" {
        let stream = futures::stream::unfold(0usize, |step| async move {
            if step > 40 {
                return None;
            }
            if step > 0 {
                tokio::time::sleep(Duration::from_millis(35)).await;
            }
            let delta = if step == 0 { "LongPart0 " } else { "tick " };
            let ev = Event::default().data(
                json!({"choices":[{"index":0,"delta":{"content":delta},"finish_reason":null}]})
                    .to_string(),
            );
            Some((Ok::<Event, Infallible>(ev), step + 1))
        });
        return Sse::new(stream.boxed()).into_response();
    }
    let reply = if usr == "turn1_transcript" {
        "<think>secret_internal_chain</think>\nSample log:\nuser\nHi\nassistant\nHello back"
    } else if usr.contains("replacement_go") {
        "Replacement complete!"
    } else {
        "Ack normal turn."
    };
    let chunks = [
        json!({"choices":[{"index":0,"delta":{"content":reply},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":5}}),
    ];
    let s = futures::stream::iter(
        chunks
            .into_iter()
            .map(|v| Ok::<Event, Infallible>(Event::default().data(v.to_string())))
            .chain(std::iter::once(Ok(Event::default().data("[DONE]")))),
    );
    Sse::new(s.boxed()).into_response()
}

pub async fn wait_boot(rx: &mut mpsc::Receiver<UiEvent>) -> ConversationId {
    let (mut cid, mut healthy) = (None, false);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            match ev {
                UiEvent::Hydrated {
                    active_conversation,
                    ..
                } => cid = Some(active_conversation),
                UiEvent::EngineStatus {
                    state: EngineHealthState::Healthy,
                    ..
                } => healthy = true,
                _ => {}
            }
        }
    }
    assert!(healthy, "runtime did not reach Healthy engine state");
    cid.expect("initial conversation hydrated")
}

pub async fn collect_until_terminal(
    rx: &mut mpsc::Receiver<UiEvent>,
    target_cid: ConversationId,
) -> (MessageId, String, MessageStatus) {
    let mut deltas = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            match ev {
                UiEvent::StreamContentDelta {
                    conversation_id,
                    delta,
                    ..
                } if conversation_id == target_cid => deltas.push_str(&delta),
                UiEvent::StreamFinished {
                    conversation_id,
                    message_id,
                    final_content,
                    ..
                } if conversation_id == target_cid => {
                    return (message_id, final_content, MessageStatus::Completed);
                }
                UiEvent::StreamCancelled {
                    conversation_id,
                    message_id,
                    final_content,
                    ..
                } if conversation_id == target_cid => {
                    return (message_id, final_content, MessageStatus::Cancelled);
                }
                UiEvent::StreamError {
                    conversation_id: Some(cid),
                    message_id: Some(mid),
                    final_content,
                    error,
                    ..
                } if cid == target_cid => {
                    return (mid, final_content.unwrap_or(error), MessageStatus::Error);
                }
                _ => {}
            }
        }
    }
    panic!("timed out waiting for terminal event on {target_cid} (partial={deltas:?})");
}
