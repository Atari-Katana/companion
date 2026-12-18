//! Integration tests verifying permanent 17-stage request lifecycle instrumentation.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Router, extract::State};
use companion::AppRuntime;
use companion_core::perf::LifecycleStage;
use companion_core::{AppConfig, ConversationId, EngineHealthState};
use companion_ui::{UiCommand, UiEvent};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

async fn spawn_perf_mock() -> std::net::SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"mock-9b"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(()): State<()>, Json(body): Json<Value>| async move {
                let usr = body["messages"]
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("");
                if !body["stream"].as_bool().unwrap_or(false) {
                    return Json(json!({
                        "choices": [{"message": {"role": "assistant", "content": r#"{"facts":[]}"#}}]
                    }))
                    .into_response();
                }
                if usr.contains("cancel_perf_test") {
                    let s = futures::stream::unfold(0usize, |step| async move {
                        if step > 20 {
                            return None;
                        }
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        let ev = Event::default().data(
                            json!({"choices":[{"index":0,"delta":{"content":"part "},"finish_reason":null}]}).to_string(),
                        );
                        Some((Ok::<Event, Infallible>(ev), step + 1))
                    });
                    return Sse::new(s.boxed()).into_response();
                }
                let chunks = (0..6)
                    .map(|i| {
                        let finish = if i == 5 { json!("stop") } else { Value::Null };
                        let mut v = json!({
                            "choices":[{"index":0,"delta":{"content":"hello "},"finish_reason":finish}]
                        });
                        if i == 5 {
                            v["usage"] = json!({"prompt_tokens": 32, "completion_tokens": 6});
                        }
                        Ok::<Event, Infallible>(Event::default().data(v.to_string()))
                    })
                    .chain(std::iter::once(Ok(Event::default().data("[DONE]"))))
                    .collect::<Vec<_>>();
                Sse::new(futures::stream::iter(chunks).boxed()).into_response()
            }),
        )
        .with_state(());
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

async fn wait_boot(rx: &mut mpsc::Receiver<UiEvent>) -> ConversationId {
    let (mut cid, mut healthy) = (None, false);
    let dl = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < dl && (cid.is_none() || !healthy) {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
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
    cid.expect("initial cid")
}

#[test]
fn lifecycle_instrumentation_captures_all_17_stages_without_pii() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let addr = rt.block_on(spawn_perf_mock());
    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("perf.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let (app, mut bridge) = AppRuntime::start(cfg).expect("boot");
    let mut erx = bridge.event_rx.take().expect("rx");
    let cid = app.block_on(wait_boot(&mut erx));
    let perf = app.perf_recorder();
    perf.clear();

    let secret_phrase = "PRIVATE_PII_TOKEN_XYZ_987654";
    for i in 0..2 {
        bridge
            .cmd_tx
            .blocking_send(UiCommand::SendMessage {
                conversation_id: cid,
                text: format!("Turn {i}: {secret_phrase}"),
            })
            .expect("send");
        app.block_on(async {
            let dl = tokio::time::Instant::now() + Duration::from_secs(10);
            while tokio::time::Instant::now() < dl {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(100), erx.recv()).await
                    && matches!(ev, UiEvent::StreamFinished { .. })
                {
                    break;
                }
            }
        });
    }

    // Wait briefly for post-turn pipeline Stage 17 (`MemoryPersistence`) to finish on turn 2.
    app.block_on(async {
        let dl = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < dl {
            let traces = perf.snapshot_traces();
            if traces.len() >= 2
                && traces[0]
                    .stages
                    .iter()
                    .any(|s| s.stage == LifecycleStage::MemoryPersistence)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });

    let traces = perf.snapshot_traces();
    assert_eq!(traces.len(), 2, "expected 2 recorded traces");
    let first = &traces[0];
    assert!(first.ok && !first.cancelled);
    assert!(first.ttft_ns.is_some());
    assert!(first.total_ns >= first.ttft_ns.unwrap_or(0));

    for stage in LifecycleStage::ALL {
        assert!(
            first.stages.iter().any(|s| s.stage == stage),
            "missing lifecycle stage {stage:?}"
        );
    }
    for s in &first.stages {
        assert!(
            s.end_ns >= s.start_ns,
            "non-monotonic bounds for {:?}",
            s.stage
        );
        assert!(
            s.exclusive_ns <= s.elapsed_ns,
            "exclusive > inclusive for {:?}",
            s.stage
        );
    }

    let second = &traces[1];
    let conn_stage = second
        .stages
        .iter()
        .find(|s| s.stage == LifecycleStage::ConnectionReuse)
        .expect("conn reuse stage");
    assert_eq!(conn_stage.op_id.as_deref(), Some("pool_reused"));

    // Verify PII never enters serialized traces or aggregated reports.
    let report = perf.aggregate_report();
    let json = serde_json::to_string(&(&traces, &report)).expect("json");
    assert!(!json.contains(secret_phrase), "PII leaked into perf trace");

    // Verify mid-stream cancellation status is propagated.
    bridge
        .cmd_tx
        .blocking_send(UiCommand::SendMessage {
            conversation_id: cid,
            text: "please run cancel_perf_test now".to_owned(),
        })
        .expect("send cancel test");
    app.block_on(async {
        let mut saw_first = false;
        let dl = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < dl {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), erx.recv()).await
            {
                match ev {
                    UiEvent::StreamContentDelta { .. } if !saw_first => {
                        saw_first = true;
                        let _ = bridge
                            .cmd_tx
                            .send(UiCommand::CancelGeneration {
                                conversation_id: cid,
                            })
                            .await;
                    }
                    UiEvent::StreamCancelled { .. } => break,
                    _ => {}
                }
            }
        }
        assert!(saw_first);
    });
    let traces_after = perf.snapshot_traces();
    assert_eq!(traces_after.len(), 3);
    assert!(traces_after[2].cancelled);
    app.shutdown();
}
