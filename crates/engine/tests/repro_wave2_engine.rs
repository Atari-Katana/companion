//! Pre-fix Wave 2A reproduction tests for `ISS-010` (`companion-engine`).

use std::net::SocketAddr;
use std::time::Duration;

use axum::routing::{get, post};
use axum::{Json, Router};
use companion_core::{EngineConfig, EngineHealthState};
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, ParsedSegment, ReasoningStreamParser,
    StreamEvent,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

async fn spawn_raw_sse_server(chunks: Vec<(Vec<u8>, u64)>) -> SocketAddr {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let mut req_buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let Ok(n) = stream.read(&mut tmp).await else {
                return;
            };
            if n == 0 {
                break;
            }
            req_buf.extend_from_slice(&tmp[..n]);
            if req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let header = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(header).await;
        let _ = stream.flush().await;
        for (bytes, delay_ms) in chunks {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let _ = stream.write_all(&bytes).await;
            let _ = stream.flush().await;
        }
        let _ = stream.shutdown().await;
    });
    addr
}

fn simple_request(prompt: &str) -> ChatRequest {
    ChatRequest::new(vec![ChatPromptMessage {
        role: "user".to_owned(),
        content: prompt.to_owned(),
    }])
}

#[tokio::test]
async fn repro_iss010_split_utf8_emoji_across_sse_chunks_corrupts() {
    let line = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"🚀\"},\"finish_reason\":null}]}\n\n";
    let emoji_idx = line.find('🚀').expect("emoji offset");
    let split_at = emoji_idx + 2;
    let first = line.as_bytes()[..split_at].to_vec();
    let mut second = line.as_bytes()[split_at..].to_vec();
    second.extend_from_slice(b"data: [DONE]\n\n");

    let addr = spawn_raw_sse_server(vec![(first, 0), (second, 25)]).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let mut rx = client
        .chat_stream(simple_request("emoji"), CancellationToken::new())
        .await
        .expect("stream");
    let mut content = String::new();
    while let Some(ev) = rx.recv().await {
        if let StreamEvent::ContentDelta(s) = ev.expect("stream event") {
            content.push_str(&s);
        }
    }
    assert!(
        !content.contains('\u{FFFD}'),
        "split UTF-8 emoji corrupted to replacement char: {content:?}"
    );
    assert_eq!(content, "🚀");
}

#[tokio::test]
async fn repro_iss010_premature_tcp_eof_without_done_or_finish_reason_errors() {
    let partial = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n".to_vec();
    let addr = spawn_raw_sse_server(vec![(partial, 0)]).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let mut rx = client
        .chat_stream(simple_request("eof"), CancellationToken::new())
        .await
        .expect("stream");
    let mut saw_error = false;
    let mut saw_finished = false;
    while let Some(item) = rx.recv().await {
        match item {
            Ok(StreamEvent::Finished { .. }) => saw_finished = true,
            Err(_) => saw_error = true,
            _ => {}
        }
    }
    assert!(
        saw_error && !saw_finished,
        "premature EOF must error instead of emitting StreamEvent::Finished (saw_error={saw_error}, saw_finished={saw_finished})"
    );
}

#[tokio::test]
async fn repro_iss010_null_error_field_in_sse_chunk_does_not_abort() {
    let payload = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"error\":null}\n\ndata: [DONE]\n\n".to_vec();
    let addr = spawn_raw_sse_server(vec![(payload, 0)]).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        ..Default::default()
    })
    .expect("client");

    let mut rx = client
        .chat_stream(simple_request("null error"), CancellationToken::new())
        .await
        .expect("stream");
    let mut content = String::new();
    let mut saw_finished = false;
    while let Some(item) = rx.recv().await {
        match item.expect("error: null must not abort SSE stream") {
            StreamEvent::ContentDelta(s) => content.push_str(&s),
            StreamEvent::Finished { .. } => saw_finished = true,
            _ => {}
        }
    }
    assert_eq!(content, "ok");
    assert!(saw_finished);
}

#[test]
fn repro_iss010_prefilled_close_think_without_open_tag_separates_reasoning() {
    let mut parser = ReasoningStreamParser::new();
    let mut content = String::new();
    let mut reasoning = String::new();
    for chunk in ["internal thought</think>answer"] {
        for seg in parser.push_content(chunk) {
            match seg {
                ParsedSegment::Content(s) => content.push_str(&s),
                ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
            }
        }
    }
    for seg in parser.finish() {
        match seg {
            ParsedSegment::Content(s) => content.push_str(&s),
            ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
        }
    }
    assert_eq!(reasoning, "internal thought");
    assert_eq!(content, "answer");
}

#[tokio::test]
async fn repro_iss010_chat_complete_preserves_message_thinking_field() {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            Json(json!({
                "id": "cmpl_thinking",
                "model": "qwen3.5",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "thinking": "deep step",
                        "content": "Final"
                    },
                    "finish_reason": "stop"
                }]
            }))
        }),
    );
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
    let resp = client
        .chat_complete(simple_request("think"))
        .await
        .expect("complete");
    assert_eq!(resp.content, "Final");
    assert_eq!(resp.reasoning_content.as_deref(), Some("deep step"));
}

#[tokio::test]
async fn repro_iss010_normalize_root_strips_repeated_v1_suffixes() {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async {
                Json(json!({
                    "object": "list",
                    "data": [{"id": "qwen3.5", "max_model_len": 32768}]
                }))
            }),
        );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}/v1/v1"),
        ..Default::default()
    })
    .expect("client");

    let health = client.health().await;
    assert_eq!(
        health.state,
        EngineHealthState::Healthy,
        "base_url with /v1/v1 left /v1 suffix and failed /health: {health:?}"
    );
    let models = client.list_models().await;
    assert!(
        models.is_ok(),
        "base_url with /v1/v1 failed /v1/models: {models:?}"
    );
}

#[test]
fn accept_iss010_new_thinking_multi_chunk_and_split_close_tag() {
    let mut thinking_parser = ReasoningStreamParser::new_thinking();
    let mut content = String::new();
    let mut reasoning = String::new();
    for chunk in ["internal ", "thought</th", "ink>answer"] {
        for seg in thinking_parser.push_content(chunk) {
            match seg {
                ParsedSegment::Content(s) => content.push_str(&s),
                ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
            }
        }
    }
    for seg in thinking_parser.finish() {
        match seg {
            ParsedSegment::Content(s) => content.push_str(&s),
            ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
        }
    }
    assert_eq!(reasoning, "internal thought");
    assert_eq!(content, "answer");

    let mut split_close = ReasoningStreamParser::new();
    let mut out_c = String::new();
    let mut out_r = String::new();
    for chunk in ["</th", "ink>visible"] {
        for seg in split_close.push_content(chunk) {
            match seg {
                ParsedSegment::Content(s) => out_c.push_str(&s),
                ParsedSegment::Reasoning(s) => out_r.push_str(&s),
            }
        }
    }
    assert!(out_r.is_empty());
    assert_eq!(out_c, "visible");
}

#[tokio::test]
async fn accept_iss010_dropped_rx_stops_chat_stream_and_blank_model_omitted() {
    use axum::response::Sse;
    use axum::response::sse::Event;
    use futures::StreamExt;
    use std::convert::Infallible;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let disconnected = Arc::new(AtomicBool::new(false));
    let seen_model_key = Arc::new(AtomicBool::new(false));
    let disc_c = Arc::clone(&disconnected);
    let model_c = Arc::clone(&seen_model_key);

    struct Guard(Arc<AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<serde_json::Value>| {
            let disc = Arc::clone(&disc_c);
            let m_flag = Arc::clone(&model_c);
            async move {
                if body.get("model").is_some() {
                    m_flag.store(true, Ordering::Release);
                }
                let s = futures::stream::unfold(Some(Guard(disc)), |g| async move {
                    let g = g?;
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    let ev = Event::default().data(
                        json!({"choices":[{"index":0,"delta":{"content":"x"},"finish_reason":null}]})
                            .to_string(),
                    );
                    Some((Ok::<Event, Infallible>(ev), Some(g)))
                });
                Sse::new(s.boxed())
            }
        }),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    assert_eq!(
        companion_engine::normalize_root_url("http://127.0.0.1:1234/v1/v1/"),
        "http://127.0.0.1:1234"
    );

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}"),
        model_id: Some("   ".to_owned()),
        stream_idle_timeout_secs: 30,
        ..Default::default()
    })
    .expect("client");

    let mut req = simple_request("drop rx");
    req.model = Some("  ".to_owned());
    let mut rx = client
        .chat_stream(req, CancellationToken::new())
        .await
        .expect("stream");
    let _ = rx.recv().await;
    drop(rx);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !disconnected.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        disconnected.load(Ordering::Acquire),
        "dropping rx must abort SSE stream promptly without waiting for idle timeout"
    );
    assert!(
        !seen_model_key.load(Ordering::Acquire),
        "blank model_id must be omitted from request JSON"
    );
}

#[tokio::test]
async fn chat_complete_serializes_penalties_stop_temperature_and_cap() {
    use std::sync::{Arc, Mutex};

    let captured = Arc::new(Mutex::new(None::<serde_json::Value>));
    let cap_clone = Arc::clone(&captured);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<serde_json::Value>| {
            let cap = Arc::clone(&cap_clone);
            async move {
                *cap.lock().expect("cap") = Some(body);
                Json(json!({
                    "id": "cmpl-pen",
                    "model": "test-model",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 1}
                }))
            }
        }),
    );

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
        temperature: Some(0.7),
        presence_penalty: Some(0.6),
        frequency_penalty: Some(0.2),
        stop: companion_engine::default_chat_stop_sequences(),
        ..simple_request("hi")
    };
    let res = client.chat_complete(req).await.expect("chat_complete");
    assert_eq!(res.content, "ok");

    let body = captured
        .lock()
        .expect("cap")
        .clone()
        .expect("captured body");
    assert_eq!(body["max_completion_tokens"], 1024);
    assert!((body["temperature"].as_f64().unwrap() - 0.7).abs() < 1e-4);
    assert!((body["presence_penalty"].as_f64().unwrap() - 0.6).abs() < 1e-4);
    assert!((body["frequency_penalty"].as_f64().unwrap() - 0.2).abs() < 1e-4);
    let stops = body["stop"].as_array().expect("stop array");
    assert!(stops.iter().any(|s| s.as_str() == Some("<|im_end|>")));
}
