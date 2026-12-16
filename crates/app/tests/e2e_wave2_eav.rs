//! E2E Wave 2A acceptance tests for combined `tools_enabled && verify_enabled` and `signals_create` toast propagation.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use companion::AppRuntime;
use companion_core::{AppConfig, EngineHealthState, ToolExecutionStatus};
use companion_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct EavMockState {
    tool_step: Arc<AtomicUsize>,
    step3_saw_tool_evidence: Arc<AtomicBool>,
    step3_leaked_draft: Arc<AtomicBool>,
    step3_prompts: Arc<Mutex<Vec<String>>>,
}

async fn spawn_eav_server(state: EavMockState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<EavMockState>, Json(body): Json<Value>| async move {
                    let has_tools = body
                        .get("tools")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty());
                    if has_tools {
                        let step = st.tool_step.fetch_add(1, Ordering::SeqCst);
                        if step == 0 {
                            return Json(json!({
                                "id": "chatcmpl-t1",
                                "object": "chat.completion",
                                "model": "Qwen3.5-9B-nvfp4",
                                "choices": [{
                                    "index": 0,
                                    "message": {
                                        "role": "assistant",
                                        "content": "",
                                        "tool_calls": [{
                                            "id": "call_signal",
                                            "type": "function",
                                            "function": {
                                                "name": "signals_create",
                                                "arguments": "{\"title\":\"Reactor Alert\",\"summary\":\"Check core temp\",\"severity\":\"critical\",\"expires_in_minutes\":30}"
                                            }
                                        }]
                                    },
                                    "finish_reason": "tool_calls"
                                }]
                            }));
                        }
                        return Json(json!({
                            "id": "chatcmpl-t2",
                            "object": "chat.completion",
                            "model": "Qwen3.5-9B-nvfp4",
                            "choices": [{
                                "index": 0,
                                "message": {
                                    "role": "assistant",
                                    "content": "TOOL_DRAFT_SECRET: Created Reactor Alert on port 9999."
                                },
                                "finish_reason": "stop"
                            }]
                        }));
                    }

                    let sys = body["messages"][0]["content"].as_str().unwrap_or("");
                    let usr = body["messages"]
                        .as_array()
                        .and_then(|a| a.last())
                        .and_then(|m| m["content"].as_str())
                        .unwrap_or("");

                    let reply = if sys.contains("Extract up to") {
                        json!({"questions": ["What alert signal was created?"]}).to_string()
                    } else if sys.contains("Answer the verification question using ONLY") {
                        st.step3_prompts.lock().unwrap().push(usr.to_owned());
                        if usr.contains("EXECUTED TOOL EVIDENCE") && usr.contains("signals_create") {
                            st.step3_saw_tool_evidence.store(true, Ordering::Release);
                        }
                        if usr.contains("TOOL_DRAFT_SECRET") {
                            st.step3_leaked_draft.store(true, Ordering::Release);
                        }
                        "Tool evidence shows critical signal Reactor Alert was created."
                            .to_owned()
                    } else if sys.contains("Compare the Draft") {
                        json!({
                            "discrepancies": [{
                                "claim": "port 9999",
                                "expected_from_evidence": "no port 9999 in tool evidence",
                                "severity": "contradiction",
                                "evidence_refs": ["app:operational_state"]
                            }]
                        })
                        .to_string()
                    } else if sys.contains("Revise the draft") {
                        "Verified: Critical signal Reactor Alert created.".to_owned()
                    } else {
                        json!({"facts": []}).to_string()
                    };

                    Json(json!({
                        "choices": [{"message": {"role": "assistant", "content": reply}}]
                    }))
                },
            ),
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
fn e2e_tools_and_verify_enabled_isolates_draft_and_surfaces_signal_toast() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let st = EavMockState::default();
    let addr = helper_rt.block_on(spawn_eav_server(st.clone()));

    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}/v1");
    cfg.storage.database_path = tmp.path().join("wave2_eav.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");
    let cmd_tx = bridge.cmd_tx.clone();

    helper_rt.block_on(async {
        let mut cid = None;
        let mut healthy = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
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
        assert!(healthy, "expected healthy mock engine via /v1 URL");

        cmd_tx
            .send(UiCommand::SetToolsEnabled(true))
            .await
            .expect("tools on");
        cmd_tx
            .send(UiCommand::SetVerificationEnabled(true))
            .await
            .expect("verify on");

        let mut tools_ack = false;
        let mut verify_ack = false;
        let tog_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < tog_deadline && !(tools_ack && verify_ack) {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            {
                match ev {
                    UiEvent::ToolsSettingChanged(true) => tools_ack = true,
                    UiEvent::VerificationSettingChanged(true) => verify_ack = true,
                    _ => {}
                }
            }
        }
        assert!(tools_ack && verify_ack);

        cmd_tx
            .send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "Create a critical Reactor Alert signal and confirm.".to_owned(),
            })
            .await
            .expect("send msg");

        let mut tool_completed = false;
        let mut saw_toast = false;
        let mut saw_report = false;
        let mut saw_finished = false;
        let mut final_delta = String::new();
        let turn_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while tokio::time::Instant::now() < turn_deadline
            && !(tool_completed && saw_toast && saw_report && saw_finished)
        {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
            {
                match ev {
                    UiEvent::ToolExecutionUpdated(rec)
                        if rec.tool_name == "signals_create"
                            && rec.status == ToolExecutionStatus::Completed =>
                    {
                        tool_completed = true;
                    }
                    UiEvent::SignalsUpdated {
                        toast_signal: Some(b),
                        ..
                    } if b.title == "Reactor Alert" => {
                        saw_toast = true;
                    }
                    UiEvent::VerificationReportReady { report, .. } => {
                        assert!(report.was_revised);
                        saw_report = true;
                    }
                    UiEvent::StreamContentDelta { delta, .. } => {
                        final_delta.push_str(&delta);
                    }
                    UiEvent::StreamFinished { .. } => {
                        saw_finished = true;
                    }
                    UiEvent::StreamError { error, .. } => {
                        panic!("unexpected StreamError: {error}");
                    }
                    _ => {}
                }
            }
        }

        assert!(tool_completed, "expected signals_create tool completion");
        assert!(saw_toast, "expected signals_create urgent toast");
        assert!(saw_report, "expected VerificationReportReady");
        assert!(saw_finished, "expected StreamFinished");
        assert_eq!(
            final_delta,
            "Verified: Critical signal Reactor Alert created."
        );
    });

    assert!(
        st.step3_saw_tool_evidence.load(Ordering::Acquire),
        "Step 3 must see executed tool evidence: {:?}",
        st.step3_prompts.lock().unwrap()
    );
    assert!(
        !st.step3_leaked_draft.load(Ordering::Acquire),
        "Step 3 blind verifier leaked TOOL_DRAFT_SECRET"
    );

    runtime.shutdown();
}
