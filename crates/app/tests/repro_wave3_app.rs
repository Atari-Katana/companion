//! Pre-fix reproduction tests for Wave 3 `ISS-023`, `ISS-024`, and `ISS-025` (App runtime, settings, auto-rename).

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration as ChronoDuration, Utc};
use companion::AppRuntime;
use companion_core::{AppConfig, QuietHoursConfig, ReminderRecord};
use companion_storage::{CalendarRepository, Database};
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
                        json!({"choices":[{"index":0,"delta":{"content":"Done."},"finish_reason":"stop"}]}),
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
    cfg.storage.database_path = tmp.path().join("wave3.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");
    cfg
}

#[test]
fn repro_iss023_startup_unfired_due_reminder_creates_beacon() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let addr = rt.block_on(spawn_minimal_server());
    let tmp = tempfile::tempdir().expect("tmp");
    let cfg = test_config(&tmp, format!("http://{addr}"));

    rt.block_on(async {
        let db = Database::open(&cfg.storage.database_path, 5000)
            .await
            .expect("open db");
        let cal_repo = CalendarRepository::new(db.clone());
        let rem = ReminderRecord {
            id: "rem-startup-catchup-1".to_owned(),
            event_id: None,
            task_id: None,
            remind_at: Utc::now() - ChronoDuration::minutes(2),
            title: "Startup Catchup Reminder".to_owned(),
            fired_at: None,
        };
        cal_repo.upsert_reminder(&rem).await.expect("seed reminder");
        db.close().await;
    });

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");

    let saw_reminder_beacon = rt.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::BeaconsUpdated { beacons, .. })) =
                tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
                && beacons
                    .iter()
                    .any(|b| b.title.contains("Startup Catchup Reminder"))
            {
                return true;
            }
        }
        let pid = runtime.persona_manager().active_snapshot().persona.id;
        runtime
            .beacons()
            .list_for_persona(pid, true)
            .await
            .unwrap_or_default()
            .iter()
            .any(|b| b.title.contains("Startup Catchup Reminder"))
    });
    runtime.shutdown();

    assert!(
        saw_reminder_beacon,
        "due unfired reminder at startup must produce an Attention Beacon, not be dropped before listener subscribes"
    );
}

#[test]
fn repro_iss024_settings_persist_across_app_runtime_restart() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let addr = rt.block_on(spawn_minimal_server());
    let tmp = tempfile::tempdir().expect("tmp");
    let cfg = test_config(&tmp, format!("http://{addr}"));

    {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd_tx = bridge.cmd_tx.clone();

        rt.block_on(async {
            let qcfg = QuietHoursConfig {
                enabled: true,
                start_hour: 21,
                start_minute: 30,
                end_hour: 8,
                end_minute: 15,
                focus_mode: false,
                reduced_motion: true,
                ..QuietHoursConfig::default()
            };
            cmd_tx
                .send(UiCommand::UpdateQuietHours(qcfg))
                .await
                .unwrap();
            cmd_tx.send(UiCommand::SetFocusMode(true)).await.unwrap();
            cmd_tx
                .send(UiCommand::SetVerificationEnabled(true))
                .await
                .unwrap();
            cmd_tx.send(UiCommand::SetToolsEnabled(true)).await.unwrap();

            let mut v_ok = false;
            let mut t_ok = false;
            let mut b_ok = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline && !(v_ok && t_ok && b_ok) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
                {
                    match ev {
                        UiEvent::VerificationSettingChanged(true) => v_ok = true,
                        UiEvent::ToolsSettingChanged(true) => t_ok = true,
                        UiEvent::BeaconsUpdated { quiet_config, .. }
                            if quiet_config.focus_mode && quiet_config.enabled =>
                        {
                            b_ok = true
                        }
                        _ => {}
                    }
                }
            }
            assert!(
                v_ok && t_ok && b_ok,
                "settings commands must apply in session 1"
            );
        });
        runtime.shutdown();
    }

    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");

    let (verify_restored, tools_restored, quiet_restored) = rt.block_on(async {
        let mut verify_val = None;
        let mut tools_val = None;
        let mut quiet_val = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline
            && (verify_val.is_none() || tools_val.is_none() || quiet_val.is_none())
        {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(250), rx2.recv()).await
            {
                match ev {
                    UiEvent::VerificationSettingChanged(v) => verify_val = Some(v),
                    UiEvent::ToolsSettingChanged(t) => tools_val = Some(t),
                    UiEvent::BeaconsUpdated { quiet_config, .. } => quiet_val = Some(quiet_config),
                    _ => {}
                }
            }
        }
        (
            verify_val.unwrap_or(false),
            tools_val.unwrap_or(false),
            quiet_val.unwrap_or_else(|| runtime2.beacons().quiet_config()),
        )
    });
    runtime2.shutdown();

    assert!(
        verify_restored,
        "verify_enabled must persist across restart"
    );
    assert!(tools_restored, "tools_enabled must persist across restart");
    assert!(
        quiet_restored.focus_mode,
        "focus_mode must persist across restart"
    );
    assert!(
        quiet_restored.enabled,
        "QuietHoursConfig.enabled must persist across restart"
    );
    assert_eq!(quiet_restored.start_hour, 21);
    assert!(quiet_restored.reduced_motion);
}

#[test]
fn repro_iss025_new_conversation_auto_renames_on_first_message_and_updates_ui() {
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

    let (new_cid, ui_renamed, db_title) = rt.block_on(async {
        let mut init_cid = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && init_cid.is_none() {
            if let Ok(Some(UiEvent::Hydrated {
                active_conversation,
                ..
            })) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
            {
                init_cid = Some(active_conversation);
            }
        }
        let init_cid = init_cid.expect("initial hydration");

        cmd_tx.send(UiCommand::NewConversation).await.unwrap();
        let mut new_cid = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && new_cid.is_none() {
            if let Ok(Some(UiEvent::Hydrated {
                active_conversation,
                ..
            })) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
                && active_conversation != init_cid
            {
                new_cid = Some(active_conversation);
            }
        }
        let new_cid = new_cid.expect("new conversation hydrated");

        cmd_tx
            .send(UiCommand::SendMessage {
                conversation_id: new_cid,
                text: "Plan my Rust sprint".to_owned(),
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
                            .any(|c| c.id == new_cid && c.title == "Plan my Rust sprint") =>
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
            .find(|c| c.id == new_cid)
            .map(|c| c.title)
            .unwrap_or_default();
        (new_cid, ui_renamed, db_title)
    });
    runtime.shutdown();

    assert_eq!(
        db_title, "Plan my Rust sprint",
        "NewConversation {new_cid} must auto-rename from 'New Chat' in SQLite"
    );
    assert!(
        ui_renamed,
        "UI must receive updated conversation title via UiEvent::Hydrated"
    );
}
