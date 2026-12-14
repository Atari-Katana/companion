//! Phase 5 E2E test verifying multi-turn Rig tool execution, live GPUI ToolExecutionUpdated cards,
//! SQLite/Calendar persistence, and full survival across AppRuntime restart.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use dreadnought_chat::AppRuntime;
use dreadnought_core::{AppConfig, EngineHealthState, ToolExecutionStatus};
use dreadnought_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct MockServerState {
    tool_step: Arc<AtomicUsize>,
}

async fn spawn_phase5_server(state: MockServerState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(st): State<MockServerState>, Json(body): Json<Value>| async move {
                let has_tools = body
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());
                if !has_tools {
                    return Json(json!({
                        "id": "chatcmpl-bg",
                        "object": "chat.completion",
                        "model": "Qwen3.5-9B-nvfp4",
                        "choices": [{
                            "index": 0,
                            "message": { "role": "assistant", "content": "{\"facts\":[]}" },
                            "finish_reason": "stop"
                        }]
                    }));
                }

                let step = st.tool_step.fetch_add(1, Ordering::SeqCst);
                if step == 0 {
                    Json(json!({
                        "id": "chatcmpl-tool-1",
                        "object": "chat.completion",
                        "model": "Qwen3.5-9B-nvfp4",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "",
                                "tool_calls": [{
                                    "id": "call_phase5_task",
                                    "type": "function",
                                    "function": {
                                        "name": "task_create",
                                        "arguments": "{\"title\":\"Phase 5 Rig Task\",\"priority\":\"high\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }]
                    }))
                } else {
                    Json(json!({
                        "id": "chatcmpl-tool-2",
                        "object": "chat.completion",
                        "model": "Qwen3.5-9B-nvfp4",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "Created Phase 5 Rig Task via tool execution."
                            },
                            "finish_reason": "stop"
                        }]
                    }))
                }
            }),
        )
        .with_state(state);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

#[test]
fn phase5_rig_agent_executes_tools_updates_ui_and_survives_restart() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let addr = helper_rt.block_on(spawn_phase5_server(MockServerState::default()));

    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("phase5.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let recorded_exec_id = {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd_tx = bridge.cmd_tx.clone();

        let exec_id = helper_rt.block_on(async {
            let mut cid = None;
            let mut healthy = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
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
            let cid = cid.expect("hydrated conversation");
            assert!(healthy, "expected healthy mock engine");

            cmd_tx
                .send(UiCommand::SetToolsEnabled(true))
                .await
                .expect("enable tools");

            let mut tools_on = false;
            let toggle_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while tokio::time::Instant::now() < toggle_deadline && !tools_on {
                if let Ok(Some(UiEvent::ToolsSettingChanged(true))) =
                    tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
                {
                    tools_on = true;
                }
            }
            assert!(tools_on, "expected ToolsSettingChanged(true)");

            cmd_tx
                .send(UiCommand::SendMessage {
                    conversation_id: cid,
                    text: "Create a high priority task for Phase 5.".to_owned(),
                })
                .await
                .expect("send msg");

            let mut saw_running = false;
            let mut completed_id = None;
            let mut saw_finished = false;
            let mut saw_task_in_ui = false;
            let turn_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
            while tokio::time::Instant::now() < turn_deadline
                && !(saw_finished && saw_task_in_ui && completed_id.is_some())
            {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                {
                    match ev {
                        UiEvent::ToolExecutionUpdated(rec) => {
                            assert_eq!(rec.tool_name, "task_create");
                            if rec.status == ToolExecutionStatus::Running {
                                saw_running = true;
                            } else if rec.status == ToolExecutionStatus::Completed {
                                completed_id = Some(rec.id);
                            }
                        }
                        UiEvent::StreamFinished { .. } => saw_finished = true,
                        UiEvent::CalendarUpdated { tasks, .. } => {
                            if tasks.iter().any(|t| t.title == "Phase 5 Rig Task") {
                                saw_task_in_ui = true;
                            }
                        }
                        UiEvent::StreamError { error, .. } => {
                            panic!("unexpected stream error: {error}");
                        }
                        _ => {}
                    }
                }
            }

            assert!(saw_running, "expected Running tool card event");
            let id = completed_id.expect("expected Completed tool card event");
            assert!(saw_finished, "expected StreamFinished");
            assert!(
                saw_task_in_ui,
                "expected newly created task in CalendarUpdated"
            );
            id
        });

        runtime.shutdown();
        exec_id
    };

    // Restart AppRuntime against the same SQLite database and verify tool card + task persist.
    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");
    helper_rt.block_on(async {
        let mut rehydrated_tool = false;
        let mut rehydrated_task = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !(rehydrated_tool && rehydrated_task) {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), rx2.recv()).await
            {
                match ev {
                    UiEvent::ToolExecutionUpdated(rec) => {
                        if rec.id == recorded_exec_id
                            && rec.status == ToolExecutionStatus::Completed
                        {
                            rehydrated_tool = true;
                        }
                    }
                    UiEvent::CalendarUpdated { tasks, .. }
                        if tasks.iter().any(|t| t.title == "Phase 5 Rig Task") =>
                    {
                        rehydrated_task = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            rehydrated_tool,
            "tool execution card should survive restart"
        );
        assert!(rehydrated_task, "created task should survive restart");
    });
    runtime2.shutdown();
}
