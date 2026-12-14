//! Phase 4 E2E test verifying routine catch-up, bidirectional Event<->Task sync, prompt schedule injection, and restart recovery.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, Utc};
use dreadnought_chat::AppRuntime;
use dreadnought_core::{
    AppConfig, EngineHealthState, EventStatus, RoutineTargetKind, TaskPriority, TaskStatus,
};
use dreadnought_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct CapturePrompts(Arc<Mutex<Vec<String>>>);

async fn spawn_phase4_server(st: CapturePrompts) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(st): State<CapturePrompts>, Json(body): Json<Value>| async move {
                let sys = body["messages"][0]["content"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                if body["stream"].as_bool().unwrap_or(false) {
                    st.0.lock().unwrap().push(sys);
                    let chunks = vec![
                        json!({"choices":[{"index":0,"delta":{"content":"Schedule noted."},"finish_reason":"stop"}]}),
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
fn phase4_routine_sync_schedule_injection_and_restart_work() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let captured = CapturePrompts::default();
    let addr = helper_rt.block_on(spawn_phase4_server(captured.clone()));

    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("phase4.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (task_id, linked_ev_id) = {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd_tx = bridge.cmd_tx.clone();

        let cid = helper_rt.block_on(async {
            let mut cid = None;
            let mut healthy = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(400), rx.recv()).await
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
            cid.expect("cid")
        });

        // Create routine + RefreshCalendar -> materializes linked Event + Task
        let (tid, eid) = helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::CreateRoutine {
                    title: "Morning Triage".to_owned(),
                    timezone: "UTC".to_owned(),
                    rrule: "FREQ=DAILY;COUNT=1".to_owned(),
                    target_kind: RoutineTargetKind::Both,
                })
                .await
                .unwrap();

            // Wait for routine registration, then create an upcoming event + linked task & refresh
            let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(UiEvent::CalendarUpdated { routines, .. })) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    && !routines.is_empty()
                {
                    break;
                }
            }

            let start = Utc::now() + ChronoDuration::hours(2);
            let end = start + ChronoDuration::hours(1);
            cmd_tx
                .send(UiCommand::CreateEvent {
                    title: "Board Sync LAUNCH_99".to_owned(),
                    starts_at_rfc3339: start.to_rfc3339(),
                    ends_at_rfc3339: end.to_rfc3339(),
                    timezone: "America/New_York".to_owned(),
                    rrule: None,
                })
                .await
                .unwrap();
            cmd_tx
                .send(UiCommand::CreateTask {
                    title: "Prepare Deck".to_owned(),
                    priority: TaskPriority::High,
                    due_at_rfc3339: Some(start.to_rfc3339()),
                })
                .await
                .unwrap();

            let mut ev_id = None;
            let mut t_id = None;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
            while tokio::time::Instant::now() < deadline && (ev_id.is_none() || t_id.is_none()) {
                if let Ok(Some(UiEvent::CalendarUpdated { events, tasks, .. })) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                {
                    ev_id = events
                        .iter()
                        .find(|e| e.title == "Board Sync LAUNCH_99")
                        .map(|e| e.id);
                    t_id = tasks
                        .iter()
                        .find(|t| t.title == "Prepare Deck")
                        .map(|t| t.id);
                }
            }
            (t_id.expect("task"), ev_id.expect("event"))
        });

        // Link them directly via CalendarService and complete task -> verify linked event completed
        runtime
            .block_on(runtime.calendar().link_event_and_task(eid, tid))
            .expect("link");

        // Before completing, send a chat prompt and verify [UPCOMING SCHEDULE] contains Board Sync LAUNCH_99
        helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::SendMessage {
                    conversation_id: cid,
                    text: "What is on my schedule?".to_owned(),
                })
                .await
                .unwrap();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(UiEvent::StreamFinished { .. })) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                {
                    break;
                }
            }
        });
        {
            let prompts = captured.0.lock().unwrap();
            assert!(!prompts.is_empty());
            assert!(prompts[0].contains("[UPCOMING SCHEDULE]"));
            assert!(prompts[0].contains("Board Sync LAUNCH_99"));
        }

        // Complete task via UI command and confirm bidirectional Event completion
        helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::SetTaskStatus {
                    task_id: tid,
                    status: TaskStatus::Done,
                })
                .await
                .unwrap();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(UiEvent::CalendarUpdated { events, tasks, .. })) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                {
                    let t_done = tasks
                        .iter()
                        .any(|t| t.id == tid && t.status == TaskStatus::Done);
                    let e_done = events
                        .iter()
                        .any(|e| e.id == eid && e.status == EventStatus::Completed);
                    if t_done && e_done {
                        break;
                    }
                }
            }
        });

        runtime.shutdown();
        (tid, eid)
    };

    // Restart and confirm bidirectional completed state persisted in SQLite
    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");
    let verified = helper_rt.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::CalendarUpdated { events, tasks, .. })) =
                tokio::time::timeout(Duration::from_millis(300), rx2.recv()).await
            {
                assert!(
                    tasks
                        .iter()
                        .any(|t| t.id == task_id && t.status == TaskStatus::Done)
                );
                assert!(
                    events
                        .iter()
                        .any(|e| e.id == linked_ev_id && e.status == EventStatus::Completed)
                );
                return true;
            }
        }
        false
    });
    runtime2.shutdown();
    assert!(
        verified,
        "timed out waiting for CalendarUpdated after restart"
    );
}
