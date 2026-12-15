//! Unit and HTTP mock tests for `CalibratedTokenCounter` and `/v1/responses/input_tokens`.

use std::sync::{Arc, Mutex};

use companion_context::CalibratedTokenCounter;
use companion_core::EngineConfig;
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use engram::TokenEstimator;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_input_tokens_server(
    status_line: &str,
    response_body: Value,
) -> (String, Arc<Mutex<Option<(String, Value)>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock listener");
    let addr = listener.local_addr().expect("local addr");
    let captured = Arc::new(Mutex::new(None));
    let captured_c = Arc::clone(&captured);
    let status_owned = status_line.to_owned();
    let body_bytes = response_body.to_string();

    tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let mut buf = Vec::new();
        let mut tmp = [0_u8; 4096];
        let mut header_end = None;
        let mut content_len = 0_usize;

        while let Ok(n) = stream.read(&mut tmp).await {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let headers_str = String::from_utf8_lossy(&buf[..pos]);
                for line in headers_str.lines() {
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
                break;
            }
        }

        if let Some(end) = header_end {
            let head = String::from_utf8_lossy(&buf[..end]);
            let req_line = head.lines().next().unwrap_or_default().to_owned();
            let body_slice = &buf[end..buf.len().min(end + content_len)];
            let parsed = serde_json::from_slice::<Value>(body_slice).unwrap_or(Value::Null);
            if let Ok(mut guard) = captured_c.lock() {
                *guard = Some((req_line, parsed));
            }
        }

        let reply = format!(
            "HTTP/1.1 {status_owned}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_bytes}",
            body_bytes.len()
        );
        let _ = stream.write_all(reply.as_bytes()).await;
        let _ = stream.shutdown().await;
    });

    (format!("http://{addr}"), captured)
}

#[test]
fn initial_ratio_is_3_8_and_estimates_accurately() {
    let counter = CalibratedTokenCounter::new();
    let default_counter = CalibratedTokenCounter::default();
    assert!((counter.chars_per_token() - 3.8).abs() < 1e-6);
    assert!((default_counter.chars_per_token() - 3.8).abs() < 1e-6);

    assert_eq!(counter.estimate(""), 0);
    assert_eq!(counter.estimate("a"), 1);
    assert_eq!(counter.estimate("hello world!"), 4);
    assert_eq!(counter.estimate(&"x".repeat(38)), 10);
}

#[test]
fn record_observed_ratio_uses_ema_and_clamps_bounds() {
    let counter = CalibratedTokenCounter::new();
    counter.record_observed_ratio(0, 10);
    counter.record_observed_ratio(10, 0);
    assert!((counter.chars_per_token() - 3.8).abs() < 1e-6);

    counter.record_observed_ratio(80, 10);
    // 0.75 * 3.8 + 0.25 * 8.0 = 4.85
    assert!((counter.chars_per_token() - 4.85).abs() < 0.01);

    let high = CalibratedTokenCounter::new();
    for _ in 0..64 {
        high.record_observed_ratio(10_000, 10);
    }
    assert!(high.chars_per_token() <= 8.0);
    assert!(high.chars_per_token() > 7.9);

    let low = CalibratedTokenCounter::new();
    for _ in 0..64 {
        low.record_observed_ratio(10, 10_000);
    }
    assert!(low.chars_per_token() >= 1.5);
    assert!(low.chars_per_token() < 1.6);
}

#[test]
fn cache_exact_hits_and_evicts_at_256_entries() {
    let counter = CalibratedTokenCounter::new();
    let target = "cached prompt for exact count lookup";
    counter.cache_exact(target, 99);
    assert_eq!(counter.estimate(target), 99);

    // Updating existing key refreshes its value without growing queue beyond capacity.
    counter.cache_exact(target, 77);
    assert_eq!(counter.estimate(target), 77);

    // Inserting 256 new distinct entries evicts the oldest entry (`target`).
    for idx in 0..256 {
        counter.cache_exact(&format!("unique-entry-{idx}"), 123);
    }
    assert_eq!(counter.estimate("unique-entry-255"), 123);
    assert_ne!(counter.estimate(target), 77);
    assert_eq!(counter.estimate(target), 10);
}

#[tokio::test]
async fn count_messages_exact_queries_http_endpoint_and_calibrates() {
    let (base_url, captured) = spawn_input_tokens_server(
        "200 OK",
        json!({"object": "response.input_tokens", "input_tokens": 42}),
    )
    .await;
    let cfg = EngineConfig {
        base_url,
        connect_timeout_secs: 2,
        ..EngineConfig::default()
    };
    let client = DreadnoughtClient::new(cfg).expect("client");
    let counter = CalibratedTokenCounter::new();

    // 336 chars / 42 tokens = 8.0 chars/token => EMA: 0.75 * 3.8 + 0.25 * 8.0 = 4.85
    let text = "a".repeat(336);
    let msgs = vec![ChatPromptMessage {
        role: "user".to_owned(),
        content: text.clone(),
    }];

    let exact = counter.count_messages_exact(&client, &msgs).await;
    assert_eq!(exact, Some(42));
    assert_eq!(counter.estimate(&text), 42);
    assert!((counter.chars_per_token() - 4.85).abs() < 0.01);

    let (req_line, body) = captured
        .lock()
        .expect("lock")
        .clone()
        .expect("captured request");
    assert!(req_line.starts_with("POST /v1/responses/input_tokens "));
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"], text);
}

#[tokio::test]
async fn count_messages_exact_returns_none_when_unreachable_or_http_error() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind ephemeral");
    let closed_addr = listener.local_addr().expect("local addr");
    drop(listener);

    let cfg = EngineConfig {
        base_url: format!("http://{closed_addr}"),
        connect_timeout_secs: 1,
        ..EngineConfig::default()
    };
    let client = DreadnoughtClient::new(cfg).expect("client");
    let counter = CalibratedTokenCounter::new();
    let msgs = vec![ChatPromptMessage {
        role: "user".to_owned(),
        content: "hello".to_owned(),
    }];

    assert_eq!(counter.count_messages_exact(&client, &msgs).await, None);
    assert!((counter.chars_per_token() - 3.8).abs() < 1e-6);

    let (err_url, _) = spawn_input_tokens_server(
        "500 Internal Server Error",
        json!({"error": {"message": "boom"}}),
    )
    .await;
    let err_cfg = EngineConfig {
        base_url: err_url,
        connect_timeout_secs: 1,
        ..EngineConfig::default()
    };
    let err_client = DreadnoughtClient::new(err_cfg).expect("client");
    assert_eq!(counter.count_messages_exact(&err_client, &msgs).await, None);
}
