//! Deterministic mock-Dreadnought Phase 10 benchmark harness (run with `--ignored --nocapture`).

use std::convert::Infallible;
use std::time::{Duration, Instant};

use axum::Json;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Router, extract::State};
use companion::AppRuntime;
use companion_core::{AppConfig, ConversationId, EngineHealthState};
use companion_ui::{UiCommand, UiEvent};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

async fn spawn_fast_mock() -> std::net::SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B"}]})) }),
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
                if usr.starts_with("bench_cancel") {
                    let s = futures::stream::unfold(0usize, |step| async move {
                        if step > 40 {
                            return None;
                        }
                        if step > 0 {
                            tokio::time::sleep(Duration::from_millis(30)).await;
                        }
                        let ev = Event::default().data(
                            json!({"choices":[{"index":0,"delta":{"content":"chunk "},"finish_reason":null}]}).to_string(),
                        );
                        Some((Ok::<Event, Infallible>(ev), step + 1))
                    });
                    return Sse::new(s.boxed()).into_response();
                }
                let chunks = (0..64)
                    .map(|i| {
                        let finish = if i == 63 { json!("stop") } else { Value::Null };
                        let mut v = json!({"choices":[{"index":0,"delta":{"content":"tok "},"finish_reason":finish}]});
                        if i == 63 {
                            v["usage"] = json!({"prompt_tokens": 40, "completion_tokens": 64});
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

fn read_rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

async fn boot_and_wait(rx: &mut mpsc::Receiver<UiEvent>) -> ConversationId {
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
    cid.expect("initial conversation")
}

#[test]
#[ignore = "Phase 10 deterministic benchmark harness run manually"]
fn phase10_chat_subsystem_runtime_benchmark() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let addr = rt.block_on(spawn_fast_mock());
    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("bench.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let rss_before_kib = read_rss_kib().unwrap_or(0);
    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");
    let cmd = bridge.cmd_tx.clone();
    let base_alive_tasks = runtime.block_on(async {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    });

    let (ttft_ms, e2e_ms, fin_ms, cancel_ms, parallel_ms) = rt.block_on(async {
        let cid = boot_and_wait(&mut rx).await;
        let (mut ttfts, mut e2es, mut fins, mut cancels) = (vec![], vec![], vec![], vec![]);

        for i in 0..10 {
            let t0 = Instant::now();
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: format!("bench_turn_{i}"),
            })
            .await
            .unwrap();
            let (mut first, mut last_delta) = (None, None);
            while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                match ev {
                    UiEvent::StreamContentDelta {
                        conversation_id, ..
                    } if conversation_id == cid => {
                        let now = Instant::now();
                        first.get_or_insert(now);
                        last_delta = Some(now);
                    }
                    UiEvent::StreamFinished {
                        conversation_id, ..
                    } if conversation_id == cid => {
                        let done = Instant::now();
                        ttfts.push(first.unwrap_or(done).duration_since(t0).as_secs_f64() * 1000.0);
                        e2es.push(done.duration_since(t0).as_secs_f64() * 1000.0);
                        fins.push(
                            done.duration_since(last_delta.unwrap_or(t0)).as_secs_f64() * 1000.0,
                        );
                        break;
                    }
                    _ => {}
                }
            }
        }

        for i in 0..5 {
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: format!("bench_cancel_{i}"),
            })
            .await
            .unwrap();
            let mut tc = None;
            while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                match ev {
                    UiEvent::StreamContentDelta {
                        conversation_id, ..
                    } if conversation_id == cid && tc.is_none() => {
                        tc = Some(Instant::now());
                        cmd.send(UiCommand::CancelGeneration {
                            conversation_id: cid,
                        })
                        .await
                        .unwrap();
                    }
                    UiEvent::StreamCancelled {
                        conversation_id, ..
                    } if conversation_id == cid => {
                        cancels.push(tc.unwrap().elapsed().as_secs_f64() * 1000.0);
                        break;
                    }
                    _ => {}
                }
            }
        }

        let mut cids = vec![cid];
        for _ in 0..3 {
            cmd.send(UiCommand::NewConversation).await.unwrap();
            while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
                if let UiEvent::Hydrated {
                    active_conversation,
                    ..
                } = ev
                {
                    cids.push(active_conversation);
                    break;
                }
            }
        }
        let tp0 = Instant::now();
        for c in &cids {
            cmd.send(UiCommand::SendMessage {
                conversation_id: *c,
                text: "bench_turn_parallel".to_owned(),
            })
            .await
            .unwrap();
        }
        let mut done_count = 0usize;
        while done_count < cids.len() {
            if let Ok(Some(UiEvent::StreamFinished { .. })) =
                tokio::time::timeout(Duration::from_secs(5), rx.recv()).await
            {
                done_count += 1;
            }
        }
        (
            ttfts,
            e2es,
            fins,
            cancels,
            tp0.elapsed().as_secs_f64() * 1000.0,
        )
    });

    let after_alive_tasks = runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    });
    let rss_after_kib = read_rss_kib().unwrap_or(0);
    runtime.shutdown();

    let mean = |xs: &[f64]| xs.iter().sum::<f64>() / xs.len().max(1) as f64;
    let total_e2e_s: f64 = e2e_ms.iter().sum::<f64>() / 1000.0;
    let tps = (64.0 * e2e_ms.len() as f64) / total_e2e_s.max(1e-6);
    println!(
        "PHASE10_BENCH turns={} cancel_runs={} mean_ttft_ms={:.3} mean_e2e_ms={:.3} mean_fin_ms={:.3} effective_tok_s={:.1} mean_cancel_ms={:.3} parallel_4conv_ms={:.3} rss_before_kib={} rss_after_kib={} tasks_before={} tasks_after={}",
        e2e_ms.len(),
        cancel_ms.len(),
        mean(&ttft_ms),
        mean(&e2e_ms),
        mean(&fin_ms),
        tps,
        mean(&cancel_ms),
        parallel_ms,
        rss_before_kib,
        rss_after_kib,
        base_alive_tasks,
        after_alive_tasks,
    );
}
