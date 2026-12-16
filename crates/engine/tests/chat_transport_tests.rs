//! Transport regression tests for C-06 (request parameters) and C-15 (SSE cancel under backpressure & buffer cap).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use axum::routing::post;
use axum::{Json, Router};
use companion_core::EngineConfig;
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, StreamEvent, default_chat_stop_sequences,
};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn repro_c15_cancel_delivers_stream_event_cancelled_even_when_channel_is_full() {
    // Emit 200 SSE deltas in rapid succession without the receiver draining `rx`,
    // saturating the 128-slot `mpsc::channel(128)` inside `DreadnoughtClient::chat_stream`.
    // Then cancel and start draining `rx`: the stream must terminate with `StreamEvent::Cancelled`
    // rather than dropping `Cancelled` via `try_send` and closing `rx` silently!
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async move {
            let stream = futures::stream::iter((0..600).map(|i| {
                let ev = Event::default().data(
                    json!({"choices":[{"index":0,"delta":{"content":format!("d{i} ")},"finish_reason":null}]})
                        .to_string(),
                );
                Ok::<Event, std::convert::Infallible>(ev)
            }))
            .chain(futures::stream::pending());
            Sse::new(stream.boxed()).into_response()
        }),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        stream_idle_timeout_secs: 10,
        ..Default::default()
    })
    .expect("client");

    let cancel = CancellationToken::new();
    let req = ChatRequest::new(vec![ChatPromptMessage {
        role: "user".to_owned(),
        content: "fill backpressure channel".to_owned(),
    }]);
    let mut rx = client
        .chat_stream(req, cancel.clone())
        .await
        .expect("chat_stream");

    // Let the SSE task fill all 128 slots and block inside `tx.send().await`.
    tokio::time::sleep(Duration::from_millis(80)).await;
    cancel.cancel();

    let mut content_events = 0usize;
    let mut saw_cancelled = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            Ok(Some(Ok(StreamEvent::Cancelled))) => {
                saw_cancelled = true;
                break;
            }
            Ok(Some(Ok(StreamEvent::ContentDelta(_)))) => {
                content_events += 1;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            Ok(Some(_)) => continue,
            Ok(None) => break,
            Err(_) => panic!("timed out draining cancelled SSE stream"),
        }
    }
    assert!(
        saw_cancelled,
        "cancelled SSE stream under full-channel backpressure MUST deliver StreamEvent::Cancelled rather than silently closing tx"
    );
    assert!(
        content_events <= 135,
        "SSE driver must abort line processing promptly on cancel instead of continuing to push {content_events}/600 deltas after cancel"
    );
}

#[tokio::test]
async fn c06_observable_request_params_drive_server_behavior_on_stream_and_complete() {
    #[derive(Clone, Default)]
    struct MockState {
        saw_stop: Arc<AtomicBool>,
    }

    let st = MockState::default();
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(st): State<MockState>, Json(body): Json<Value>| async move {
                let temp = body["temperature"].as_f64().unwrap_or(0.0);
                let pp = body["presence_penalty"].as_f64().unwrap_or(0.0);
                let fp = body["frequency_penalty"].as_f64().unwrap_or(0.0);
                let top_p = body["top_p"].as_f64().unwrap_or(0.0);
                let max_tok = body["max_completion_tokens"].as_u64().unwrap_or(0);
                let stops = body["stop"].as_array().cloned().unwrap_or_default();
                let has_im_end = stops.iter().any(|s| s.as_str() == Some("<|im_end|>"));
                if has_im_end {
                    st.saw_stop.store(true, Ordering::Release);
                }

                // Server behavior varies deterministically based on received parameters.
                let reply = if temp > 0.5 && pp > 0.1 && fp > 0.05 && top_p > 0.8 && max_tok >= 512 && has_im_end {
                    "CALIBRATED_PARAMS_OK"
                } else {
                    "DEGRADED_PARAMS"
                };

                if body["stream"].as_bool().unwrap_or(false) {
                    let ev = Event::default().data(
                        json!({"choices":[{"index":0,"delta":{"content":reply},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":4}})
                            .to_string(),
                    );
                    let done = Event::default().data("[DONE]");
                    Sse::new(futures::stream::iter([Ok::<_, std::convert::Infallible>(ev), Ok(done)]).boxed())
                        .into_response()
                } else {
                    Json(json!({
                        "id": "cmpl-c06",
                        "model": "mock-qwen",
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": reply}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 9, "completion_tokens": 4}
                    }))
                    .into_response()
                }
            }),
        )
        .with_state(st.clone());

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let req = ChatRequest {
        max_completion_tokens: Some(1024),
        temperature: Some(0.65),
        top_p: Some(0.95),
        presence_penalty: Some(0.3),
        frequency_penalty: Some(0.15),
        stop: default_chat_stop_sequences(),
        ..ChatRequest::new(vec![ChatPromptMessage {
            role: "user".to_owned(),
            content: "check".to_owned(),
        }])
    };

    let sync_res = client.chat_complete(req.clone()).await.expect("complete");
    assert_eq!(sync_res.content, "CALIBRATED_PARAMS_OK");

    let mut rx = client
        .chat_stream(req, CancellationToken::new())
        .await
        .expect("stream");
    let mut streamed = String::new();
    while let Some(ev) = rx.recv().await {
        if let StreamEvent::ContentDelta(s) = ev.expect("stream event") {
            streamed.push_str(&s);
        }
    }
    assert_eq!(streamed, "CALIBRATED_PARAMS_OK");
    assert!(st.saw_stop.load(Ordering::Acquire));
}

#[tokio::test]
async fn c15_oversized_newline_less_sse_line_errors_without_oom() {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async move {
            let prefix = futures::stream::once(async {
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::from_static(b"data: "))
            });
            let chunks = futures::stream::iter((0..20).map(|_| {
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(vec![b'x'; 256 * 1024]))
            }));
            let stream = prefix.chain(chunks).chain(futures::stream::pending());
            axum::response::Response::builder()
                .status(200)
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .expect("resp")
        }),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        stream_idle_timeout_secs: 30,
        ..Default::default()
    })
    .expect("client");
    let req = ChatRequest::new(vec![ChatPromptMessage {
        role: "user".to_owned(),
        content: "giant line".to_owned(),
    }]);
    let mut rx = client
        .chat_stream(req, CancellationToken::new())
        .await
        .expect("stream");
    let item = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("buffer cap must abort promptly without waiting for 30s idle timeout or EOF")
        .expect("error item");
    assert!(
        item.is_err(),
        "oversized newline-less SSE stream must error cleanly: {item:?}"
    );
}
