//! Full end-to-end Phase 1 lifecycle tests against an axum Dreadnought contract server.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use companion::AppRuntime;
use companion_core::{AppConfig, EngineHealthState, MessageRole, MessageStatus};
use companion_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct ServerState {
    cancelled_observed: Arc<AtomicBool>,
    first_chat_req: Arc<std::sync::Mutex<Option<Value>>>,
}

struct DisconnectGuard(Arc<AtomicBool>);
impl Drop for DisconnectGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

async fn spawn_e2e_server(st: ServerState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async {
                Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]}))
            }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(st): State<ServerState>, Json(body): Json<Value>| async move {
                {
                    let mut slot = st.first_chat_req.lock().expect("req lock");
                    if slot.is_none() {
                        *slot = Some(body.clone());
                    }
                }
                let prompt = body["messages"]
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("");

                if prompt == "cancel_me" {
                    let flag = Arc::clone(&st.cancelled_observed);
                    let stream = futures::stream::unfold(
                        (0usize, Some(DisconnectGuard(flag))),
                        |(step, guard)| async move {
                            let guard = guard?;
                            if step == 0 {
                                let ev = Event::default().data(
                                    json!({"choices":[{"index":0,"delta":{"content":"Part1 "},"finish_reason":null}]})
                                        .to_string(),
                                );
                                return Some((Ok::<Event, Infallible>(ev), (1, Some(guard))));
                            }
                            if step > 40 {
                                return None;
                            }
                            tokio::time::sleep(Duration::from_millis(40)).await;
                            let ev = Event::default().data(
                                json!({"choices":[{"index":0,"delta":{"content":"tail "},"finish_reason":null}]})
                                    .to_string(),
                            );
                            Some((Ok::<Event, Infallible>(ev), (step + 1, Some(guard))))
                        },
                    );
                    return Sse::new(futures::StreamExt::boxed(stream));
                }

                let chunks = vec![
                    json!({"choices":[{"index":0,"delta":{"content":"<think>check</think>Hello "},"finish_reason":null}]}),
                    json!({"choices":[{"index":0,"delta":{"content":"E2E!"},"finish_reason":"stop"}],"usage":{"prompt_tokens":8,"completion_tokens":3}}),
                ];
                let stream = futures::stream::iter(
                    chunks
                        .into_iter()
                        .map(|v| Ok::<Event, Infallible>(Event::default().data(v.to_string())))
                        .chain(std::iter::once(Ok(Event::default().data("[DONE]")))),
                );
                Sse::new(futures::StreamExt::boxed(stream))
            }),
        )
        .with_state(st);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

#[test]
fn full_e2e_stream_cancel_heartbeat_and_restart_persistence() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("helper rt");
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let first_req = Arc::new(std::sync::Mutex::new(None));
    let addr = helper_rt.block_on(spawn_e2e_server(ServerState {
        cancelled_observed: Arc::clone(&cancel_flag),
        first_chat_req: Arc::clone(&first_req),
    }));

    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("e2e.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let conv_id = {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start runtime");
        let mut event_rx = bridge.event_rx.take().expect("event_rx");
        let cmd_tx = bridge.cmd_tx.clone();

        // Wait for hydration + healthy engine status
        let (cid, saw_healthy) = helper_rt.block_on(async {
            let mut cid = None;
            let mut healthy = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await
                {
                    match ev {
                        UiEvent::Hydrated {
                            active_conversation,
                            ..
                        } => cid = Some(active_conversation),
                        UiEvent::EngineStatus {
                            state: EngineHealthState::Healthy,
                            ..
                        } => {
                            healthy = true;
                        }
                        _ => {}
                    }
                }
            }
            (cid.expect("hydrated"), healthy)
        });
        assert!(saw_healthy);

        // Turn 1: Complete streaming with <think> separation
        helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::SendMessage {
                    conversation_id: cid,
                    text: "say hi".to_owned(),
                })
                .await
                .expect("send");

            let mut finished = false;
            let mut content = String::new();
            let mut reasoning = String::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && !finished {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await
                {
                    match ev {
                        UiEvent::StreamContentDelta { delta, .. } => content.push_str(&delta),
                        UiEvent::StreamReasoningDelta { delta, .. } => reasoning.push_str(&delta),
                        UiEvent::StreamFinished { .. } => finished = true,
                        _ => {}
                    }
                }
            }
            assert!(finished);
            assert_eq!(content, "Hello E2E!");
            assert_eq!(reasoning, "check");

            let req_body = first_req
                .lock()
                .expect("first_req lock")
                .clone()
                .expect("captured streaming turn body");
            assert!(
                req_body["temperature"].as_f64().unwrap_or(0.0) > 0.0,
                "streaming turn must send positive temperature to avoid greedy repetition loop: {req_body}"
            );
            assert!(
                req_body["presence_penalty"].as_f64().unwrap_or(0.0) > 0.0,
                "streaming turn must send presence_penalty: {req_body}"
            );
            assert!(
                req_body["max_completion_tokens"].as_u64().unwrap_or(0) >= 1024,
                "streaming turn must raise max_completion_tokens above Dreadnought 128 default: {req_body}"
            );
            let stops = req_body["stop"].as_array().expect("stop array");
            assert!(
                stops.iter().any(|s| s.as_str() == Some("<|im_end|>")),
                "streaming turn must include <|im_end|> stop sequence: {req_body}"
            );
        });

        // Turn 2: Mid-stream cancellation preserving partial text
        helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::SendMessage {
                    conversation_id: cid,
                    text: "cancel_me".to_owned(),
                })
                .await
                .expect("send cancel turn");

            let mut partial = String::new();
            let mut saw_cancelled = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && !saw_cancelled {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await
                {
                    match ev {
                        UiEvent::StreamContentDelta { delta, .. } => {
                            partial.push_str(&delta);
                            if partial.contains("Part1") {
                                cmd_tx
                                    .send(UiCommand::CancelGeneration {
                                        conversation_id: cid,
                                    })
                                    .await
                                    .expect("send cancel");
                            }
                        }
                        UiEvent::StreamCancelled { .. } => saw_cancelled = true,
                        _ => {}
                    }
                }
            }
            assert!(saw_cancelled);
            assert!(partial.starts_with("Part1"));
        });

        // Verify heartbeat ticked cleanly
        std::thread::sleep(Duration::from_millis(1150));
        assert!(runtime.heartbeat().diagnostics().borrow().tick_seq >= 1);

        runtime.shutdown();
        cid
    };

    // Restart runtime against same SQLite file and verify exact history survived
    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart runtime");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");
    let restored_msgs = helper_rt.block_on(async {
        loop {
            match tokio::time::timeout(Duration::from_secs(3), rx2.recv()).await {
                Ok(Some(UiEvent::Hydrated {
                    active_conversation,
                    messages,
                    ..
                })) => {
                    assert_eq!(active_conversation, conv_id);
                    break messages;
                }
                Ok(Some(_)) => continue,
                other => panic!("expected Hydrated event, got {other:?}"),
            }
        }
    });
    assert_eq!(restored_msgs.len(), 4);
    assert_eq!(restored_msgs[0].role, MessageRole::User);
    assert_eq!(restored_msgs[1].content, "Hello E2E!");
    assert_eq!(restored_msgs[1].reasoning_content.as_deref(), Some("check"));
    assert_eq!(restored_msgs[1].status, MessageStatus::Completed);
    assert_eq!(restored_msgs[3].status, MessageStatus::Cancelled);
    assert!(restored_msgs[3].content.starts_with("Part1"));
    runtime2.shutdown();
}

#[test]
fn recovers_visible_reply_when_stream_exhausts_budget_in_think() {
    let helper_rt = tokio::runtime::Runtime::new().expect("rt");
    let addr = helper_rt.block_on(async {
        let app = Router::new()
            .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
            .route(
                "/v1/models",
                get(|| async {
                    Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]}))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|Json(body): Json<Value>| async move {
                    if body["stream"].as_bool().unwrap_or(false) {
                        let chunks = vec![
                            json!({"choices":[{"index":0,"delta":{"content":"<think>exhaustive thoughts without closing tag"},"finish_reason":"length"}],"usage":{"prompt_tokens":12,"completion_tokens":100}}),
                        ];
                        let stream = futures::stream::iter(
                            chunks
                                .into_iter()
                                .map(|v| Ok::<Event, Infallible>(Event::default().data(v.to_string())))
                                .chain(std::iter::once(Ok(Event::default().data("[DONE]")))),
                        );
                        Sse::new(futures::StreamExt::boxed(stream)).into_response()
                    } else {
                        assert!(
                            body.get("response_format").is_none(),
                            "recovery request must omit response_format for Dreadnought GPU fast-path: {body}"
                        );
                        Json(json!({
                            "id": "chatcmpl-rec",
                            "model": "Qwen3.5-9B-nvfp4",
                            "choices": [{"message": {"role": "assistant", "content": "Recovered direct answer."}, "finish_reason": "stop"}],
                            "usage": {"prompt_tokens": 18, "completion_tokens": 5}
                        }))
                        .into_response()
                    }
                }),
            );
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    });

    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("think_recover.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start runtime");
    let mut event_rx = bridge.event_rx.take().expect("event_rx");
    let cid = helper_rt.block_on(async {
        let (mut cid, mut healthy) = (None, false);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
            if let Ok(Some(ev)) =
                tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await
            {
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
        assert!(healthy);
        let cid = cid.expect("hydrated");
        bridge
            .cmd_tx
            .send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "Hello?".to_owned(),
            })
            .await
            .expect("send");

        let (mut content, mut finished, mut tok_cnt) = (String::new(), false, None);
        let d2 = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < d2 && !finished {
            if let Ok(Some(ev)) =
                tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await
            {
                match ev {
                    UiEvent::StreamContentDelta { delta, .. } => content.push_str(&delta),
                    UiEvent::StreamFinished { token_count, .. } => {
                        tok_cnt = token_count;
                        finished = true;
                    }
                    UiEvent::StreamError { error, .. } => panic!("unexpected error: {error}"),
                    _ => {}
                }
            }
        }
        assert!(finished);
        assert_eq!(content, "Recovered direct answer.");
        assert_eq!(tok_cnt, Some(105));
        cid
    });
    let msgs = runtime
        .block_on(runtime.repo().list_messages(cid))
        .expect("msgs");
    assert_eq!(msgs[1].status, MessageStatus::Completed);
    assert_eq!(msgs[1].content, "Recovered direct answer.");
    runtime.shutdown();
}
