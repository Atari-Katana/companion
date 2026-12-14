//! Contract test server and E2E transport tests mirroring Dreadnought's HTTP/SSE API.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dreadnought_core::{EngineConfig, EngineHealthState};
use dreadnought_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, EngineError, StreamEvent,
};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
struct FixtureState {
    require_key: Option<String>,
    server_saw_disconnect: Arc<AtomicBool>,
}

fn check_auth(headers: &HeaderMap, required: Option<&str>) -> bool {
    let Some(expected) = required else {
        return true;
    };
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {expected}"))
}

async fn spawn_contract_server(state: FixtureState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|State(st): State<FixtureState>, headers: HeaderMap| async move {
                if !check_auth(&headers, st.require_key.as_deref()) {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": {"message": "bad key", "code": "invalid_api_key"}})),
                    )
                        .into_response();
                }
                Json(json!({
                    "object": "list",
                    "data": [{"id": "Qwen3.5-9B-nvfp4", "max_model_len": 32768, "architecture": "Qwen3"}]
                }))
                .into_response()
            }),
        )
        .route("/v1/chat/completions", post(handle_chat))
        .with_state(state);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

async fn handle_chat(
    State(st): State<FixtureState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !check_auth(&headers, st.require_key.as_deref()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"message": "unauthorized", "code": "invalid_api_key"}})),
        )
            .into_response();
    }
    let prompt = body["messages"][0]["content"].as_str().unwrap_or("");
    let stream = body["stream"].as_bool().unwrap_or(false);

    if !stream {
        return Json(json!({
            "id": "chatcmpl_1",
            "model": "Qwen3.5-9B-nvfp4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "<think>plan</think>Sync OK"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 4}
        }))
        .into_response();
    }

    if prompt == "slow_cancel" {
        let flag = Arc::clone(&st.server_saw_disconnect);
        let stream_body = futures::stream::unfold(
            (0usize, Some(DropFlag(flag))),
            |(i, guard)| async move {
                let guard = guard?;
                if i == 0 {
                    let ev = Event::default().data(
                    json!({"choices":[{"index":0,"delta":{"content":"Partial "},"finish_reason":null}]})
                        .to_string(),
                );
                    return Some((Ok::<Event, Infallible>(ev), (1, Some(guard))));
                }
                if i > 50 {
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                let ev = Event::default().data(
                json!({"choices":[{"index":0,"delta":{"content":"more "},"finish_reason":null}]})
                    .to_string(),
            );
                Some((Ok::<Event, Infallible>(ev), (i + 1, Some(guard))))
            },
        );
        return Sse::new(stream_body).into_response();
    }

    let chunks = vec![
        json!({"choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"content":"<th"},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"content":"ink>reason"},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"content":"ing</think>Answer "},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"reasoning_content":"extra "},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{"content":"body."},"finish_reason":"stop"}], "usage":{"prompt_tokens":10,"completion_tokens":6}}),
    ];
    let s = futures::stream::iter(
        chunks
            .into_iter()
            .map(|c| Ok::<Event, Infallible>(Event::default().data(c.to_string())))
            .chain(std::iter::once(Ok(Event::default().data("[DONE]")))),
    );
    Sse::new(s.boxed()).into_response()
}

#[tokio::test]
async fn contract_streaming_reasoning_and_sync_work() {
    let addr = spawn_contract_server(FixtureState::default()).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}/v1"),
        ..Default::default()
    })
    .expect("client");

    let health = client.health().await;
    assert_eq!(health.state, EngineHealthState::Healthy);

    let models = client.list_models().await.expect("models");
    assert_eq!(models[0].id, "Qwen3.5-9B-nvfp4");

    let sync = client
        .chat_complete(ChatRequest::new(vec![ChatPromptMessage {
            role: "user".to_owned(),
            content: "hi".to_owned(),
        }]))
        .await
        .expect("sync");
    assert_eq!(sync.content, "Sync OK");
    assert_eq!(sync.reasoning_content.as_deref(), Some("plan"));

    let mut rx = client
        .chat_stream(
            ChatRequest::new(vec![ChatPromptMessage {
                role: "user".to_owned(),
                content: "stream".to_owned(),
            }]),
            CancellationToken::new(),
        )
        .await
        .expect("stream");

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut finished = false;
    while let Some(item) = rx.recv().await {
        match item.expect("stream event") {
            StreamEvent::ContentDelta(s) => content.push_str(&s),
            StreamEvent::ReasoningDelta(s) => reasoning.push_str(&s),
            StreamEvent::Finished { .. } => finished = true,
            _ => {}
        }
    }
    assert!(finished);
    assert_eq!(content, "Answer body.");
    assert_eq!(reasoning, "reasoningextra ");
}

#[tokio::test]
async fn mid_stream_cancellation_aborts_http_and_preserves_partial() {
    let disconnect_flag = Arc::new(AtomicBool::new(false));
    let addr = spawn_contract_server(FixtureState {
        require_key: None,
        server_saw_disconnect: Arc::clone(&disconnect_flag),
    })
    .await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let cancel = CancellationToken::new();
    let mut rx = client
        .chat_stream(
            ChatRequest::new(vec![ChatPromptMessage {
                role: "user".to_owned(),
                content: "slow_cancel".to_owned(),
            }]),
            cancel.clone(),
        )
        .await
        .expect("stream");

    let first = rx.recv().await.expect("first").expect("ok");
    assert_eq!(first, StreamEvent::ContentDelta("Partial ".to_owned()));
    cancel.cancel();

    let mut saw_cancelled = false;
    while let Some(ev) = rx.recv().await {
        if matches!(ev.expect("ok"), StreamEvent::Cancelled) {
            saw_cancelled = true;
            break;
        }
    }
    assert!(saw_cancelled);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(disconnect_flag.load(Ordering::Acquire));
}

#[tokio::test]
async fn unauthorized_error_is_never_swallowed() {
    let addr = spawn_contract_server(FixtureState {
        require_key: Some("secret-key".to_owned()),
        server_saw_disconnect: Arc::new(AtomicBool::new(false)),
    })
    .await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        api_key: Some("wrong-key".to_owned()),
        ..Default::default()
    })
    .expect("client");

    let err = client.list_models().await.expect_err("must fail 401");
    assert!(matches!(err, EngineError::Unauthorized(_)));
}
