//! Phase 6 E2E test verifying Attention Beacons generation, Rig Beacon tools,
//! `[ACTIVE ATTENTION BEACONS]` prompt injection, strict persona isolation, and startup reconciliation.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, Utc};
use dreadnought_calendar::CreateTaskParams;
use dreadnought_chat::AppRuntime;
use dreadnought_core::{
    AppConfig, DomainEvent, EngineHealthState, SyncOrigin, TaskPriority, TaskStatus,
};
use dreadnought_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct MockState {
    tool_step: Arc<AtomicUsize>,
    captured_system_prompts: Arc<Mutex<Vec<String>>>,
}

async fn spawn_phase6_server(state: MockState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(st): State<MockState>, Json(body): Json<Value>| async move {
                let msg_dump = body
                    .get("messages")
                    .map(|m| m.to_string())
                    .unwrap_or_default();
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

                if !msg_dump.is_empty() {
                    st.captured_system_prompts.lock().unwrap().push(msg_dump);
                }

                let step = st.tool_step.fetch_add(1, Ordering::SeqCst);
                if step == 0 {
                    Json(json!({
                        "id": "chatcmpl-b1",
                        "object": "chat.completion",
                        "model": "Qwen3.5-9B-nvfp4",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "",
                                "tool_calls": [{
                                    "id": "call_beacon_create",
                                    "type": "function",
                                    "function": {
                                        "name": "beacons_create",
                                        "arguments": "{\"title\":\"Persona A Confidential Check\",\"summary\":\"Verify A telemetry\",\"severity\":\"actionable\",\"expires_in_minutes\":60}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }]
                    }))
                } else {
                    Json(json!({
                        "id": "chatcmpl-b2",
                        "object": "chat.completion",
                        "model": "Qwen3.5-9B-nvfp4",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "Acknowledged beacon telemetry."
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
fn phase6_beacons_tools_context_persona_isolation_and_reconciliation_work() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let mock_state = MockState::default();
    let addr = helper_rt.block_on(spawn_phase6_server(mock_state.clone()));

    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("phase6.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let overdue_task_id = {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd_tx = bridge.cmd_tx.clone();

        let (persona_a, persona_b, task_id) = {
            let cid_a_and_pa = helper_rt.block_on(async {
                let mut cid_a = None;
                let mut persona_a = None;
                let mut healthy = false;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while tokio::time::Instant::now() < deadline
                    && (cid_a.is_none() || persona_a.is_none() || !healthy)
                {
                    if let Ok(Some(ev)) =
                        tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    {
                        match ev {
                            UiEvent::Hydrated {
                                active_conversation,
                                ..
                            } => cid_a = Some(active_conversation),
                            UiEvent::PersonasUpdated { active_persona, .. } => {
                                persona_a = Some(active_persona.id);
                            }
                            UiEvent::EngineStatus {
                                state: EngineHealthState::Healthy,
                                ..
                            } => healthy = true,
                            _ => {}
                        }
                    }
                }
                assert!(healthy, "mock engine must be healthy");
                (cid_a.expect("cid_a"), persona_a.expect("persona_a"))
            });

            // Create an overdue task, emit a DomainEvent, evaluate beacons, and trigger UI refresh.
            let task_id = runtime.block_on(async {
                let task = runtime
                    .calendar()
                    .create_task(CreateTaskParams {
                        title: "Overdue Phase 6 Audit".to_owned(),
                        description: String::new(),
                        priority: TaskPriority::High,
                        due_at: Some(Utc::now() - ChronoDuration::hours(2)),
                        parent_task_id: None,
                        dependencies: Vec::new(),
                        linked_event_id: None,
                    })
                    .await
                    .expect("create task");
                runtime
                    .event_bus()
                    .publish(DomainEvent::LibraryFilesDetected {
                        count: 1,
                        paths_preview: vec!["architecture.md".to_owned()],
                    });
                let _ = runtime.beacons().evaluate_tick(Utc::now(), None).await;
                task.id
            });

            let (cid_a, persona_a) = cid_a_and_pa;
            let (persona_a, persona_b) = helper_rt.block_on(async {
                cmd_tx
                    .send(UiCommand::RefreshBeacons)
                    .await
                    .expect("refresh beacons");
                let mut saw_overdue_beacon = false;
                let mut saw_library_beacon = false;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while tokio::time::Instant::now() < deadline
                    && !(saw_overdue_beacon && saw_library_beacon)
                {
                    if let Ok(Some(UiEvent::BeaconsUpdated { beacons, .. })) =
                        tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    {
                        if beacons
                            .iter()
                            .any(|b| b.title.contains("Overdue Phase 6 Audit"))
                        {
                            saw_overdue_beacon = true;
                        }
                        if beacons.iter().any(|b| b.title.contains("new library file")) {
                            saw_library_beacon = true;
                        }
                    }
                }
                assert!(
                    saw_overdue_beacon && saw_library_beacon,
                    "expected overdue task and library beacons in UI"
                );

                // Turn 1 on Persona A with Tools ON creates a Persona-A custom beacon via Rig.
                cmd_tx
                    .send(UiCommand::SetToolsEnabled(true))
                    .await
                    .expect("tools on");
                cmd_tx
                    .send(UiCommand::SendMessage {
                        conversation_id: cid_a,
                        text: "Create a beacon for Persona A.".to_owned(),
                    })
                    .await
                    .expect("send A");

                let mut saw_custom = false;
                let mut finished_a = false;
                let turn_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
                while tokio::time::Instant::now() < turn_deadline && !(saw_custom && finished_a) {
                    if let Ok(Some(ev)) =
                        tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    {
                        match ev {
                            UiEvent::BeaconsUpdated { beacons, .. }
                                if beacons
                                    .iter()
                                    .any(|b| b.title == "Persona A Confidential Check") =>
                            {
                                saw_custom = true;
                            }
                            UiEvent::StreamFinished { .. } => finished_a = true,
                            UiEvent::StreamError { error, .. } => panic!("unexpected err: {error}"),
                            _ => {}
                        }
                    }
                }
                assert!(saw_custom && finished_a);

                // Create Persona B -> UI beacons must isolate Persona A's beacon & prompt context excludes it.
                cmd_tx
                    .send(UiCommand::CreatePersona {
                        name: "Persona B".to_owned(),
                        system_prompt: "You are Persona B.".to_owned(),
                        voice_provider: "none".to_owned(),
                        voice_id: "default".to_owned(),
                    })
                    .await
                    .expect("create B");

                let mut persona_b = None;
                let p_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
                while tokio::time::Instant::now() < p_deadline && persona_b.is_none() {
                    if let Ok(Some(UiEvent::PersonasUpdated { personas, .. })) =
                        tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                        && let Some(p) = personas.iter().find(|p| p.name == "Persona B")
                    {
                        persona_b = Some(p.id);
                    }
                }
                let persona_b = persona_b.expect("persona B");
                cmd_tx
                    .send(UiCommand::SwitchPersona {
                        persona_id: persona_b,
                    })
                    .await
                    .expect("switch B");

                let mut cid_b = None;
                let mut isolated_ui = false;
                let sw_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
                while tokio::time::Instant::now() < sw_deadline && (cid_b.is_none() || !isolated_ui)
                {
                    if let Ok(Some(ev)) =
                        tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    {
                        match ev {
                            UiEvent::Hydrated {
                                active_conversation,
                                ..
                            } => cid_b = Some(active_conversation),
                            UiEvent::BeaconsUpdated { beacons, .. }
                                if !beacons
                                    .iter()
                                    .any(|b| b.title == "Persona A Confidential Check") =>
                            {
                                isolated_ui = true;
                            }
                            _ => {}
                        }
                    }
                }
                let cid_b = cid_b.expect("cid_b");
                assert!(isolated_ui, "Persona B UI must exclude Persona A beacons");

                // Send turn on Persona B -> prompt must contain Global beacons, NOT Persona A custom beacon.
                cmd_tx
                    .send(UiCommand::SendMessage {
                        conversation_id: cid_b,
                        text: "Check active beacons on B.".to_owned(),
                    })
                    .await
                    .expect("send B");
                let b_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
                let mut finished_b = false;
                while tokio::time::Instant::now() < b_deadline && !finished_b {
                    if let Ok(Some(UiEvent::StreamFinished { .. })) =
                        tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    {
                        finished_b = true;
                    }
                }
                assert!(finished_b);
                (persona_a, persona_b)
            });

            (persona_a, persona_b, task_id)
        };

        let _ = (persona_a, persona_b);
        let prompts = mock_state.captured_system_prompts.lock().unwrap();
        let last_prompt = prompts.last().expect("prompt B captured");
        assert!(last_prompt.contains("[ACTIVE ATTENTION BEACONS]"));
        assert!(last_prompt.contains("Overdue Phase 6 Audit"));
        assert!(!last_prompt.contains("Persona A Confidential Check"));

        // Mark task Done before shutdown, then restart AppRuntime to verify startup reconciliation resolves it.
        runtime.block_on(async {
            runtime
                .calendar()
                .set_task_status(task_id, TaskStatus::Done, SyncOrigin::Direct)
                .await
                .expect("mark task done");
        });
        runtime.shutdown();
        task_id
    };

    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");
    let _ = overdue_task_id;
    helper_rt.block_on(async {
        let mut reconciled_ui = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !reconciled_ui {
            if let Ok(Some(UiEvent::BeaconsUpdated { beacons, .. })) =
                tokio::time::timeout(Duration::from_millis(300), rx2.recv()).await
                && let Some(b) = beacons
                    .iter()
                    .find(|b| b.title.contains("Overdue Phase 6 Audit"))
                && b.state.is_terminal()
            {
                reconciled_ui = true;
            }
        }
        assert!(
            reconciled_ui,
            "completed task overdue beacon must be reconciled to terminal on restart"
        );
    });
    runtime2.shutdown();
}
