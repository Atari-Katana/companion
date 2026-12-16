//! Wave 3 Stage B acceptance tests for `crates/app` (`ISS-023`, `ISS-025`).

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, Utc};
use companion::AppRuntime;
use companion_calendar::CreateTaskParams;
use companion_core::{AppConfig, DomainEvent, TaskPriority};
use companion_ui::{UiCommand, UiEvent};
use serde_json::json;
use tokio::net::TcpListener;

async fn spawn_minimal_server() -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|Json(body): Json<serde_json::Value>| async move {
                if body["stream"].as_bool().unwrap_or(false) {
                    let chunks = vec![
                        json!({"choices":[{"index":0,"delta":{"content":"Ok."},"finish_reason":"stop"}]}),
                    ];
                    let stream = futures::stream::iter(
                        chunks
                            .into_iter()
                            .map(|v| Ok::<Event, Infallible>(Event::default().data(v.to_string())))
                            .chain(std::iter::once(Ok(Event::default().data("[DONE]")))),
                    );
                    Sse::new(futures::StreamExt::boxed(stream))
                } else {
                    let stream = futures::stream::once(async {
                        Ok::<Event, Infallible>(Event::default().data("[DONE]"))
                    });
                    Sse::new(futures::StreamExt::boxed(stream))
                }
            }),
        );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

fn test_config(tmp: &tempfile::TempDir, base_url: String) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = base_url;
    cfg.storage.database_path = tmp.path().join("accept_wave3.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");
    cfg
}

#[test]
fn accept_general_conversation_auto_renames_and_updates_ui() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let addr = rt.block_on(spawn_minimal_server());
    let tmp = tempfile::tempdir().expect("tmp");
    let cfg = test_config(&tmp, format!("http://{addr}"));

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");
    let cmd_tx = bridge.cmd_tx.clone();

    let (cid, ui_renamed, db_title) = rt.block_on(async {
        let mut init_cid = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && init_cid.is_none() {
            if let Ok(Some(UiEvent::Hydrated {
                active_conversation,
                conversations,
                ..
            })) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
                && conversations
                    .iter()
                    .any(|c| c.id == active_conversation && c.title == "General")
            {
                init_cid = Some(active_conversation);
            }
        }
        let cid = init_cid.expect("initial General conversation");

        cmd_tx
            .send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "  Summarize Q4 roadmap  ".to_owned(),
            })
            .await
            .unwrap();

        let mut finished = false;
        let mut ui_renamed = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !(finished && ui_renamed) {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
            {
                match ev {
                    UiEvent::ConversationsUpdated { conversations, .. }
                    | UiEvent::Hydrated { conversations, .. }
                        if conversations
                            .iter()
                            .any(|c| c.id == cid && c.title == "Summarize Q4 roadmap") =>
                    {
                        ui_renamed = true;
                    }
                    UiEvent::StreamFinished { .. } => finished = true,
                    _ => {}
                }
            }
        }

        let pid = runtime.persona_manager().active_snapshot().persona.id;
        let db_title = runtime
            .repo()
            .list_conversations(pid)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.id == cid)
            .map(|c| c.title)
            .unwrap_or_default();
        (cid, ui_renamed, db_title)
    });
    runtime.shutdown();

    assert_eq!(db_title, "Summarize Q4 roadmap", "conv {cid} must rename");
    assert!(ui_renamed, "UI must receive Hydrated update for General");
}

#[test]
fn accept_event_bus_lagged_reconciles_missed_beacons() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let addr = rt.block_on(spawn_minimal_server());
    let tmp = tempfile::tempdir().expect("tmp");
    let cfg = test_config(&tmp, format!("http://{addr}"));

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");

    let reconciled = rt.block_on(async {
        // Seed an overdue task, then burst >256 no-op DomainEvents to force RecvError::Lagged.
        runtime
            .calendar()
            .create_task(CreateTaskParams {
                title: "Lagged Recovery Task".to_owned(),
                description: String::new(),
                priority: TaskPriority::High,
                due_at: Some(Utc::now() - ChronoDuration::hours(1)),
                parent_task_id: None,
                dependencies: Vec::new(),
                linked_event_id: None,
            })
            .await
            .unwrap();

        let dummy_cid = runtime
            .persona_manager()
            .active_snapshot()
            .active_conversation;
        for _ in 0..320 {
            runtime
                .event_bus()
                .publish(DomainEvent::ConversationUpdated {
                    conversation_id: dummy_cid,
                });
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::BeaconsUpdated { beacons, .. })) =
                tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
                && beacons
                    .iter()
                    .any(|b| b.title.contains("Lagged Recovery Task"))
            {
                return true;
            }
        }
        false
    });
    runtime.shutdown();

    assert!(
        reconciled,
        "EventBus RecvError::Lagged must trigger evaluate_tick + BeaconsUpdated reconciliation"
    );
}
