//! Repeated concurrency, burst ordering, thread switch, and DB failure E2E tests (Scenarios 5-7, 15-16, C-01..C-05).

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use companion::AppRuntime;
use companion_core::tuning::{TuningConfig, install_tuning, reset_tuning};
use companion_core::{AppConfig, ConversationId, EngineHealthState, MessageRole, MessageStatus};
use companion_ui::{UiCommand, UiEvent};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct ConcurrencyMock {
    in_flight_per_tag: Arc<Mutex<HashMap<String, usize>>>,
    max_concurrent_per_tag: Arc<Mutex<HashMap<String, usize>>>,
}

async fn spawn_concurrency_server(st: ConcurrencyMock) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"mock-qwen"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(st): State<ConcurrencyMock>, Json(body): Json<Value>| async move {
                let usr = body["messages"]
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("")
                    .to_owned();
                if !body["stream"].as_bool().unwrap_or(false) {
                    return Json(json!({"choices":[{"message":{"role":"assistant","content":r#"{"facts":[]}"#}}]})).into_response();
                }

                let tag = usr.split(':').next().unwrap_or("default").to_owned();
                {
                    let mut inf = st.in_flight_per_tag.lock().unwrap();
                    let cur = inf.entry(tag.clone()).or_insert(0);
                    *cur += 1;
                    let mut maxm = st.max_concurrent_per_tag.lock().unwrap();
                    let mx = maxm.entry(tag.clone()).or_insert(0);
                    if *cur > *mx {
                        *mx = *cur;
                    }
                }

                struct SlotGuard {
                    tag: String,
                    map: Arc<Mutex<HashMap<String, usize>>>,
                }
                impl Drop for SlotGuard {
                    fn drop(&mut self) {
                        if let Ok(mut inf) = self.map.lock()
                            && let Some(c) = inf.get_mut(&self.tag)
                        {
                            *c = c.saturating_sub(1);
                        }
                    }
                }
                let guard = SlotGuard {
                    tag: tag.clone(),
                    map: Arc::clone(&st.in_flight_per_tag),
                };

                let slow = usr.contains("SLOW");
                let stream = futures::stream::unfold((0usize, Some(guard)), move |(step, guard)| {
                    let usr_c = usr.clone();
                    async move {
                        let guard = guard?;
                        if slow {
                            if step > 18 {
                                return None;
                            }
                            tokio::time::sleep(Duration::from_millis(25)).await;
                            let ev = Event::default().data(
                                json!({"choices":[{"index":0,"delta":{"content":format!("S{step} ")},"finish_reason":if step == 18 { Some("stop") } else { None }}]})
                                    .to_string(),
                            );
                            return Some((Ok::<Event, Infallible>(ev), (step + 1, Some(guard))));
                        }
                        if step == 0 {
                            tokio::time::sleep(Duration::from_millis(15)).await;
                            let ev = Event::default().data(
                                json!({"choices":[{"index":0,"delta":{"content":format!("OK:{usr_c}")},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3}})
                                    .to_string(),
                            );
                            return Some((Ok::<Event, Infallible>(ev), (1, Some(guard))));
                        }
                        if step == 1 {
                            return Some((Ok(Event::default().data("[DONE]")), (2, Some(guard))));
                        }
                        None
                    }
                });
                Sse::new(stream.boxed()).into_response()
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
fn concurrency_burst_parallel_conversations_and_thread_switch_repeat_cleanly() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    for iter in 0..3 {
        let st = ConcurrencyMock::default();
        let addr = rt.block_on(spawn_concurrency_server(st.clone()));
        let tmp = tempfile::tempdir().expect("tmp");
        let mut cfg = AppConfig::default();
        cfg.engine.base_url = format!("http://{addr}");
        cfg.storage.database_path = tmp.path().join(format!("conc_{iter}.db"));
        cfg.typography.fonts_dir = tmp.path().join("fonts");
        cfg.library_dir = tmp.path().join("lib");

        let mut tuning = TuningConfig::default();
        tuning.pipeline.preempt_background_on_send = false;
        install_tuning(tuning);

        let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd = bridge.cmd_tx.clone();

        let (cid_a, cid_b) = rt.block_on(async {
            let (mut cid_a, mut healthy) = (None, false);
            let d0 = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < d0 && (cid_a.is_none() || !healthy) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
                {
                    match ev {
                        UiEvent::Hydrated {
                            active_conversation,
                            ..
                        } => cid_a = Some(active_conversation),
                        UiEvent::EngineStatus {
                            state: EngineHealthState::Healthy,
                            ..
                        } => healthy = true,
                        _ => {}
                    }
                }
            }
            let cid_a = cid_a.expect("cid_a");
            assert!(healthy);

            // Create Conversation B cleanly.
            cmd.send(UiCommand::NewConversation).await.unwrap();
            let mut cid_b = None;
            let d1 = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < d1 && cid_b.is_none() {
                if let Ok(Some(UiEvent::Hydrated {
                    active_conversation,
                    ..
                })) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
                    && active_conversation != cid_a
                {
                    cid_b = Some(active_conversation);
                }
            }
            let cid_b = cid_b.expect("cid_b");

            // Scenario 7: Simultaneous A (slow) and B (fast) — B must complete BEFORE slow A finishes!
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid_a,
                text: "convA:SLOW".to_owned(),
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(40)).await;
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid_b,
                text: "convB:fast_parallel".to_owned(),
            })
            .await
            .unwrap();

            let (mut b_done, mut a_done) = (false, false);
            let mut b_finished_first = false;
            let d2 = tokio::time::Instant::now() + Duration::from_secs(6);
            while tokio::time::Instant::now() < d2 && !(a_done && b_done) {
                if let Ok(Some(UiEvent::StreamFinished {
                    conversation_id, ..
                })) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
                {
                    if conversation_id == cid_b {
                        b_done = true;
                        if !a_done {
                            b_finished_first = true;
                        }
                    } else if conversation_id == cid_a {
                        a_done = true;
                    }
                }
            }
            assert!(b_done && a_done);
            assert!(
                b_finished_first,
                "fast Conversation B must not be serialized behind slow Conversation A (iter={iter})"
            );

            // Rapid 3-message burst (`M1`, `M2`, `M3`) on A while switching active view to B mid-burst!
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid_a,
                text: "burstA:SLOW_M1".to_owned(),
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(45)).await;
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid_a,
                text: "burstA:M2_superseded".to_owned(),
            })
            .await
            .unwrap();
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid_a,
                text: "burstA:M3_final".to_owned(),
            })
            .await
            .unwrap();
            cmd.send(UiCommand::SelectConversation {
                conversation_id: cid_b,
            })
            .await
            .unwrap();

            let mut m3_done = false;
            let d3 = tokio::time::Instant::now() + Duration::from_secs(6);
            while tokio::time::Instant::now() < d3 && !m3_done {
                if let Ok(Some(UiEvent::StreamFinished {
                    conversation_id,
                    final_content,
                    ..
                })) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
                    && conversation_id == cid_a
                    && final_content.contains("burstA:M3_final")
                {
                    m3_done = true;
                }
            }
            assert!(m3_done, "final burst M3 turn must complete cleanly");

            // Check mock saw zero concurrent overlap for same-conversation burst tag!
            let max_burst = *st
                .max_concurrent_per_tag
                .lock()
                .unwrap()
                .get("burstA")
                .unwrap_or(&0);
            assert!(
                max_burst <= 1,
                "same-conversation turns overlapped concurrently (max={max_burst})"
            );

            // Verify DB retained ALL user messages (convA + M1 + M2 + M3) without dropping M2!
            let msgs_a = runtime.repo().list_messages(cid_a).await.expect("list A");
            let user_texts: Vec<&str> = msgs_a
                .iter()
                .filter(|m| m.role == MessageRole::User)
                .map(|m| m.content.as_str())
                .collect();
            assert_eq!(
                user_texts,
                vec![
                    "convA:SLOW",
                    "burstA:SLOW_M1",
                    "burstA:M2_superseded",
                    "burstA:M3_final"
                ]
            );
            assert!(
                msgs_a
                    .iter()
                    .any(|m| m.role == MessageRole::Assistant && m.status == MessageStatus::Completed && m.content == "OK:burstA:M3_final")
            );
            assert!(msgs_a.iter().all(|m| m.status != MessageStatus::Streaming));
            assert!(
                msgs_a
                    .iter()
                    .any(|m| m.content == "burstA:M2_superseded" && m.status == MessageStatus::Cancelled),
                "superseded user message must remain as Cancelled audit row: {msgs_a:?}"
            );
            let filtered = companion_context::filter_history_records(
                &msgs_a,
                companion_context::HistoryPolicy::default(),
            );
            assert!(
                filtered.iter().all(|m| m.content != "burstA:M2_superseded"),
                "superseded user message must be excluded from prompt history: {filtered:?}"
            );
            assert!(filtered.iter().any(|m| m.content == "burstA:M3_final"));
            (cid_a, cid_b)
        });

        // Also verify delete conversation while streaming drains cleanly and shutdown stays clean.
        rt.block_on(async {
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid_a,
                text: "delA:SLOW".to_owned(),
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(40)).await;
            cmd.send(UiCommand::DeleteConversation {
                conversation_id: cid_a,
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;
            let pid = runtime.persona_manager().active_snapshot().persona.id;
            let convs = runtime.repo().list_conversations(pid).await.unwrap();
            assert!(convs.iter().any(|c| c.id == cid_b));
            assert!(!convs.iter().any(|c| c.id == cid_a));
        });

        runtime.shutdown();
        reset_tuning();
    }
}

#[test]
fn persistence_failure_or_deleted_conv_never_emits_stream_finished() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let st = ConcurrencyMock::default();
    let addr = rt.block_on(spawn_concurrency_server(st));
    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("dbfail.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");
    let cmd = bridge.cmd_tx.clone();

    let finished_cnt = Arc::new(AtomicUsize::new(0));
    let fc = Arc::clone(&finished_cnt);
    rt.block_on(async {
        let mut cid = None;
        let d0 = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < d0 && cid.is_none() {
            if let Ok(Some(UiEvent::Hydrated {
                active_conversation,
                ..
            })) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            {
                cid = Some(active_conversation);
            }
        }
        let fake_missing = ConversationId::new();
        let _ = cid;
        cmd.send(UiCommand::SendMessage {
            conversation_id: fake_missing,
            text: "cannot persist".to_owned(),
        })
        .await
        .unwrap();
        let d1 = tokio::time::Instant::now() + Duration::from_millis(300);
        while tokio::time::Instant::now() < d1 {
            if let Ok(Some(UiEvent::StreamFinished { .. })) =
                tokio::time::timeout(Duration::from_millis(100), rx.recv()).await
            {
                fc.fetch_add(1, Ordering::AcqRel);
            }
        }
    });
    assert_eq!(finished_cnt.load(Ordering::Acquire), 0);
    runtime.shutdown();
}
