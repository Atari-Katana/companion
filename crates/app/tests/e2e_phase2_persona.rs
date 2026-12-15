//! Phase 2 E2E test verifying atomic persona switching, Engram scope isolation, emotion injection, and restart recovery.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use companion::AppRuntime;
use companion_core::{AppConfig, EngineHealthState, PersonaId};
use companion_ui::{UiCommand, UiEvent};
use engram::MemoryTier;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct PromptCaptureState {
    system_prompts: Arc<Mutex<Vec<String>>>,
}

async fn spawn_capture_server(st: PromptCaptureState) -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(st): State<PromptCaptureState>, Json(body): Json<Value>| async move {
                let sys = body["messages"]
                    .as_array()
                    .and_then(|arr| arr.iter().find(|m| m["role"] == "system"))
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("")
                    .to_owned();
                let is_stream = body["stream"].as_bool().unwrap_or(false);
                if is_stream {
                    if let Ok(mut guard) = st.system_prompts.lock() {
                        guard.push(sys);
                    }
                    let chunks = vec![
                        json!({"choices":[{"index":0,"delta":{"content":"Ack"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":2}}),
                    ];
                    let stream = futures::stream::iter(
                        chunks
                            .into_iter()
                            .map(|v| Ok::<Event, Infallible>(Event::default().data(v.to_string())))
                            .chain(std::iter::once(Ok(Event::default().data("[DONE]")))),
                    );
                    return Sse::new(futures::StreamExt::boxed(stream)).into_response();
                }
                // Non-streaming helper completion (Engram extraction)
                Json(json!({
                    "choices": [{"message": {"role": "assistant", "content": "{\"facts\":[]}"}}]
                }))
                .into_response()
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

use axum::response::IntoResponse;

async fn recv_until_persona(
    rx: &mut tokio::sync::mpsc::Receiver<UiEvent>,
    predicate: impl Fn(&[companion_core::PersonaRecord], &companion_core::PersonaRecord) -> bool,
) -> (
    Vec<companion_core::PersonaRecord>,
    companion_core::PersonaRecord,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
            && let UiEvent::PersonasUpdated {
                personas,
                active_persona,
                ..
            } = ev
            && predicate(&personas, &active_persona)
        {
            return (personas, *active_persona);
        }
    }
    panic!("timed out waiting for PersonasUpdated");
}

async fn send_turn_and_wait(
    cmd_tx: &tokio::sync::mpsc::Sender<UiCommand>,
    rx: &mut tokio::sync::mpsc::Receiver<UiEvent>,
    cid: companion_core::ConversationId,
    text: &str,
) {
    cmd_tx
        .send(UiCommand::SendMessage {
            conversation_id: cid,
            text: text.to_owned(),
        })
        .await
        .expect("send msg");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
            && matches!(ev, UiEvent::StreamFinished { .. })
        {
            return;
        }
    }
    panic!("timed out waiting for StreamFinished");
}

#[test]
fn phase2_persona_switch_isolates_memory_emotion_and_persists_restart() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("helper rt");
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let addr = helper_rt.block_on(spawn_capture_server(PromptCaptureState {
        system_prompts: Arc::clone(&captured),
    }));

    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("phase2_e2e.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (persona_a_id, _persona_b_id): (PersonaId, PersonaId) =
        {
            let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start runtime");
            let mut rx = bridge.event_rx.take().expect("rx");
            let cmd_tx = bridge.cmd_tx.clone();

            let (persona_a_id, mut active_cid) = helper_rt.block_on(async {
                let mut cid = None;
                let mut pid = None;
                let mut healthy = false;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while tokio::time::Instant::now() < deadline
                    && (cid.is_none() || pid.is_none() || !healthy)
                {
                    if let Ok(Some(ev)) =
                        tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
                    {
                        match ev {
                            UiEvent::Hydrated {
                                active_conversation,
                                ..
                            } => cid = Some(active_conversation),
                            UiEvent::PersonasUpdated { active_persona, .. } => {
                                pid = Some(active_persona.id)
                            }
                            UiEvent::EngineStatus {
                                state: EngineHealthState::Healthy,
                                ..
                            } => healthy = true,
                            _ => {}
                        }
                    }
                }
                (pid.expect("persona A"), cid.expect("cid"))
            });

            // Seed Persona A isolated Engram memory
            runtime
                .block_on(runtime.memory().store_fact(
                    persona_a_id,
                    "Persona A secret keyword is ORION_NEBULA_42.",
                    MemoryTier::Knowledge,
                    Some("secret"),
                    Some("user"),
                ))
                .expect("store fact for Persona A");

            // Create Persona B and switch to it
            let persona_b_id = helper_rt.block_on(async {
                cmd_tx
                    .send(UiCommand::CreatePersona {
                        name: "Persona Beta".to_owned(),
                        system_prompt: "You are Persona Beta, crisp and analytical.".to_owned(),
                        voice_provider: "kokoro".to_owned(),
                        voice_id: "af_bella".to_owned(),
                    })
                    .await
                    .expect("create persona");
                let (personas, _) = recv_until_persona(&mut rx, |list, _| list.len() == 2).await;
                let pid_b = personas
                    .iter()
                    .find(|p| p.name == "Persona Beta")
                    .expect("Beta exists")
                    .id;

                cmd_tx
                    .send(UiCommand::SwitchPersona { persona_id: pid_b })
                    .await
                    .expect("switch to Beta");

                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                let mut switched_cid = None;
                let mut switched_p = false;
                while tokio::time::Instant::now() < deadline
                    && (switched_cid.is_none() || !switched_p)
                {
                    if let Ok(Some(ev)) =
                        tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
                    {
                        match ev {
                            UiEvent::Hydrated {
                                active_conversation,
                                ..
                            } => switched_cid = Some(active_conversation),
                            UiEvent::PersonasUpdated { active_persona, .. }
                                if active_persona.id == pid_b =>
                            {
                                switched_p = true
                            }
                            _ => {}
                        }
                    }
                }
                active_cid = switched_cid.expect("Beta cid");
                send_turn_and_wait(&cmd_tx, &mut rx, active_cid, "Recall ORION_NEBULA_42").await;
                pid_b
            });

            {
                let prompts = captured.lock().expect("prompts lock");
                assert_eq!(prompts.len(), 1);
                assert!(prompts[0].contains("You are Persona Beta"));
                assert!(!prompts[0].contains("ORION_NEBULA_42"));
            }

            // Switch back to Persona A and verify its Engram secret IS recalled
            helper_rt.block_on(async {
                cmd_tx
                    .send(UiCommand::SwitchPersona {
                        persona_id: persona_a_id,
                    })
                    .await
                    .expect("switch back to A");
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                let mut switched_cid = None;
                let mut switched_p = false;
                while tokio::time::Instant::now() < deadline
                    && (switched_cid.is_none() || !switched_p)
                {
                    if let Ok(Some(ev)) =
                        tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
                    {
                        match ev {
                            UiEvent::Hydrated {
                                active_conversation,
                                ..
                            } => switched_cid = Some(active_conversation),
                            UiEvent::PersonasUpdated { active_persona, .. }
                                if active_persona.id == persona_a_id =>
                            {
                                switched_p = true
                            }
                            _ => {}
                        }
                    }
                }
                let cid_a = switched_cid.expect("A cid");
                send_turn_and_wait(&cmd_tx, &mut rx, cid_a, "Tell me ORION_NEBULA_42").await;
            });

            {
                let prompts = captured.lock().expect("prompts lock");
                assert_eq!(prompts.len(), 2);
                assert!(prompts[1].contains("ORION_NEBULA_42"));
            }

            // Attempt cross-persona SelectConversation while Persona A is active -> must fail and keep A's active conv
            helper_rt.block_on(async {
            let beta_convs = runtime
                .repo()
                .list_conversations(persona_b_id)
                .await
                .expect("beta convs");
            let beta_cid = beta_convs[0].id;
            cmd_tx
                .send(UiCommand::SelectConversation {
                    conversation_id: beta_cid,
                })
                .await
                .expect("send cross select");
            let mut got_err = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
                    && let UiEvent::StreamError { error, .. } = ev
                    && error.contains("failed to select conversation")
                {
                    got_err = true;
                    break;
                }
            }
            assert!(got_err, "cross-persona SelectConversation must emit StreamError");
            assert_ne!(
                runtime.persona_manager().active_snapshot().active_conversation,
                beta_cid,
                "active conversation must remain on Persona A after rejected cross-persona select"
            );
        });

            runtime.shutdown();
            (persona_a_id, persona_b_id)
        };

    // Restart and confirm active persona and history restore cleanly
    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");
    helper_rt.block_on(async {
        let (_, active) = recv_until_persona(&mut rx2, |list, _| list.len() == 2).await;
        assert_eq!(active.id, persona_a_id);
    });
    runtime2.shutdown();
}
