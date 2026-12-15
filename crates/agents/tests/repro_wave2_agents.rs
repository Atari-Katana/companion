//! Pre-fix Wave 2A reproduction tests for `ISS-011` and `ISS-013` (`companion-agents`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use companion_agents::{
    AgentDefinition, AgentError, AgentExecutionService, AgentServices, to_rig_history,
};
use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_core::{
    BeaconScope, BeaconSeverity, BeaconState, ConversationId, EngineConfig, EventBus,
    LibraryFileId, LibraryFileRecord, LibraryFileStatus, MessageId, MessageRecord, MessageRole,
    MessageStatus, PersonaId, QuietHoursConfig, ToolExecutionStatus, VoiceMetadata,
};
use companion_engine::DreadnoughtClient;
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_progress::ProgressService;
use companion_storage::{
    ChatRepository, Database, LibraryRepository, PersonaRepository, ToolRepository,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct ReproServerState {
    step: Arc<AtomicUsize>,
    auth_headers: Arc<Mutex<Vec<Option<String>>>>,
    tool_messages: Arc<Mutex<Vec<String>>>,
    tool_name: String,
    tool_args_json: String,
}

async fn spawn_repro_server(tool_name: &str, tool_args_json: String) -> (String, ReproServerState) {
    let state = ReproServerState {
        step: Arc::new(AtomicUsize::new(0)),
        auth_headers: Arc::new(Mutex::new(Vec::new())),
        tool_messages: Arc::new(Mutex::new(Vec::new())),
        tool_name: tool_name.to_owned(),
        tool_args_json,
    };

    let app =
        Router::new()
            .route(
                "/v1/models",
                get(|| async {
                    Json(json!({
                        "object": "list",
                        "data": [{ "id": "qwen3.5-9b-nvfp4", "object": "model" }]
                    }))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(
                    |State(st): State<ReproServerState>,
                     headers: HeaderMap,
                     Json(req): Json<Value>| async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        st.auth_headers.lock().unwrap().push(auth);

                        if let Some(msgs) = req.get("messages").and_then(Value::as_array) {
                            for m in msgs {
                                if m.get("role").and_then(Value::as_str) == Some("tool")
                                    && let Some(content) = m.get("content").and_then(Value::as_str)
                                {
                                    st.tool_messages.lock().unwrap().push(content.to_owned());
                                }
                            }
                        }

                        let n = st.step.fetch_add(1, Ordering::SeqCst);
                        if n == 0 && !st.tool_name.is_empty() {
                            Json(json!({
                                "id": "cmpl-1",
                                "object": "chat.completion",
                                "model": "qwen3.5-9b-nvfp4",
                                "choices": [{
                                    "index": 0,
                                    "message": {
                                        "role": "assistant",
                                        "content": "",
                                        "tool_calls": [{
                                            "id": "call_1",
                                            "type": "function",
                                            "function": {
                                                "name": st.tool_name,
                                                "arguments": st.tool_args_json
                                            }
                                        }]
                                    },
                                    "finish_reason": "tool_calls"
                                }]
                            }))
                        } else {
                            Json(json!({
                                "id": "cmpl-2",
                                "object": "chat.completion",
                                "model": "qwen3.5-9b-nvfp4",
                                "choices": [{
                                    "index": 0,
                                    "message": {
                                        "role": "assistant",
                                        "content": "Done."
                                    },
                                    "finish_reason": "stop"
                                }]
                            }))
                        }
                    },
                ),
            )
            .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), state)
}

struct Harness {
    tmp: TempDir,
    persona_b: PersonaId,
    conv_id: ConversationId,
    message_id: MessageId,
    beacons: BeaconService,
    lib_repo: LibraryRepository,
    tool_repo: ToolRepository,
    services: AgentServices,
}

async fn setup_harness(
    updates_tx: Option<mpsc::Sender<companion_core::ToolExecutionRecord>>,
) -> Harness {
    let tmp = TempDir::new().expect("tempdir");
    let lib_dir = tmp.path().join("library");
    std::fs::create_dir_all(&lib_dir).expect("mkdir library");
    let db = Database::open(&tmp.path().join("repro_agents.db"), 2_000)
        .await
        .expect("open db");
    let bus = EventBus::new(64);
    let chat_repo = ChatRepository::new(db.clone());
    let persona_repo = PersonaRepository::new(db.clone());

    let persona_a = persona_repo
        .create_persona(
            "PersonaA".into(),
            "You are Persona A.".into(),
            None,
            VoiceMetadata::default(),
            [0.0, 0.0, 0.0],
            0.05,
        )
        .await
        .expect("persona A")
        .id;
    let persona_b = persona_repo
        .create_persona(
            "PersonaB".into(),
            "You are Persona B.".into(),
            None,
            VoiceMetadata::default(),
            [0.0, 0.0, 0.0],
            0.05,
        )
        .await
        .expect("persona B")
        .id;

    let conv = chat_repo
        .create_conversation(persona_a, "Repro Conv")
        .await
        .expect("conv");
    let msg = MessageRecord {
        id: MessageId::new(),
        conversation_id: conv.id,
        persona_id: persona_a,
        role: MessageRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        status: MessageStatus::Streaming,
        token_count: None,
        created_at: Utc::now(),
    };
    chat_repo.insert_message(&msg).await.expect("insert msg");

    let memory = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("open memory");
    let progress = ProgressService::new(500, bus.clone());
    let library = LibraryService::new(lib_dir, &db, memory.clone(), progress, bus.clone());
    let calendar = CalendarService::new(&db, bus.clone());
    let beacons = BeaconService::new(&db, bus, QuietHoursConfig::default());
    let tool_repo = ToolRepository::new(db.clone());
    let lib_repo = LibraryRepository::new(db);

    let services = AgentServices {
        persona_id: persona_a,
        memory,
        library,
        calendar,
        beacons: beacons.clone(),
        tool_repo: tool_repo.clone(),
        updates_tx,
    };

    Harness {
        tmp,
        persona_b,
        conv_id: conv.id,
        message_id: msg.id,
        beacons,
        lib_repo,
        tool_repo,
        services,
    }
}

fn mk_client(base_url: String) -> DreadnoughtClient {
    DreadnoughtClient::new(EngineConfig {
        base_url,
        ..Default::default()
    })
    .expect("client")
}

async fn run_prompt(
    client: &DreadnoughtClient,
    h: &Harness,
    prompt: &str,
) -> Result<companion_agents::AgentRunResult, AgentError> {
    AgentExecutionService::run_turn(
        client,
        &AgentDefinition::default(),
        &h.services,
        Vec::new(),
        prompt,
        h.message_id,
        CancellationToken::new(),
    )
    .await
}

#[tokio::test]
async fn repro_iss011_build_dreadnought_model_handles_base_url_with_v1_suffix() {
    let (base_root, _st) = spawn_repro_server("", String::new()).await;
    let client = mk_client(format!("{base_root}/v1"));
    let h = setup_harness(None).await;
    let res = run_prompt(&client, &h, "Hello").await;
    assert!(
        res.is_ok(),
        "base_url ending in /v1 must not hit /v1/v1/chat/completions 404: {res:?}"
    );
}

#[tokio::test]
async fn repro_iss011_unconfigured_api_key_omits_fabricated_bearer_auth() {
    let (base_url, st) = spawn_repro_server("", String::new()).await;
    let client = mk_client(base_url);
    let h = setup_harness(None).await;
    run_prompt(&client, &h, "Hello").await.expect("run_turn");

    let auths = st.auth_headers.lock().unwrap().clone();
    assert!(
        auths.iter().all(|a| a.is_none()),
        "unconfigured api_key must not send fabricated Authorization header: {auths:?}"
    );
}

#[tokio::test]
async fn repro_iss013_beacons_resolve_rejects_cross_persona_beacon() {
    let h = setup_harness(None).await;
    let private_b = h
        .beacons
        .create_custom(
            BeaconScope::Persona(h.persona_b),
            "Persona B Private".to_owned(),
            "Private beacon".to_owned(),
            BeaconSeverity::Advisory,
            None,
            "test",
        )
        .await
        .expect("create_custom")
        .beacon
        .expect("beacon");

    let args = json!({
        "beacon_id": private_b.id.to_string(),
        "resolution_note": "cross-persona attempt"
    })
    .to_string();
    let (base_url, _st) = spawn_repro_server("beacons_resolve", args).await;
    let res = run_prompt(&mk_client(base_url), &h, "Resolve that beacon")
        .await
        .expect("turn");

    assert_eq!(res.tool_executions.len(), 1);
    assert_ne!(
        res.tool_executions[0].status,
        ToolExecutionStatus::Completed,
        "Persona A must not resolve Persona B's private beacon"
    );
    let still_active = h
        .beacons
        .list_for_persona(h.persona_b, true)
        .await
        .expect("list B");
    assert_eq!(still_active[0].state, BeaconState::Active);
}

#[tokio::test]
async fn repro_iss013_tool_error_preserves_actionable_message_for_llm() {
    let args = json!({
        "title": "Inverted",
        "starts_at": "2026-12-20T15:00:00Z",
        "ends_at": "2026-12-20T14:00:00Z"
    })
    .to_string();
    let (base_url, st) = spawn_repro_server("calendar_create_event", args).await;
    let h = setup_harness(None).await;
    run_prompt(&mk_client(base_url), &h, "Schedule event")
        .await
        .expect("turn");

    let tool_msgs = st.tool_messages.lock().unwrap().clone();
    assert!(!tool_msgs.is_empty());
    assert_ne!(
        tool_msgs[0], "the tool failed",
        "LLM received generic redacted error instead of actionable error"
    );
    assert!(
        tool_msgs[0].contains("ends_at"),
        "expected actionable ends_at detail, got: {:?}",
        tool_msgs[0]
    );
}

#[tokio::test]
async fn repro_iss013_cancel_mid_tool_finalizes_running_record_in_sqlite() {
    let (tx, mut rx) = mpsc::channel(16);
    let h = setup_harness(Some(tx)).await;

    let mut big_text = String::new();
    for i in 0..8_000 {
        big_text.push_str(&format!(
            "Fact line {i}: companion local memory chunking test payload.\n"
        ));
    }
    let big_path = h.tmp.path().join("library").join("big.txt");
    std::fs::write(&big_path, &big_text).expect("write big.txt");
    let now = Utc::now();
    h.lib_repo
        .upsert_file(&LibraryFileRecord {
            id: LibraryFileId::new(),
            rel_path: "big.txt".to_owned(),
            size_bytes: big_text.len() as u64,
            mtime_ns: 1,
            content_hash: None,
            extension: "txt".to_owned(),
            status: LibraryFileStatus::Deferred,
            deferred_until: None,
            declined_at: None,
            chunk_count: 0,
            last_error: None,
            updated_at: now,
        })
        .await
        .expect("upsert big.txt");

    let (base_url, _st) = spawn_repro_server(
        "library_ingest_deferred",
        json!({"rel_path": "big.txt"}).to_string(),
    )
    .await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url,
        ..Default::default()
    })
    .expect("client");

    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    let services = h.services.clone();
    let msg_id = h.message_id;
    let handle = tokio::spawn(async move {
        AgentExecutionService::run_turn(
            &client,
            &AgentDefinition::default(),
            &services,
            Vec::new(),
            "Ingest big.txt",
            msg_id,
            cancel_clone,
        )
        .await
    });

    while let Some(rec) = rx.recv().await {
        if rec.status == ToolExecutionStatus::Running {
            cancel.cancel();
            break;
        }
    }

    let run_res = handle.await.expect("join");
    assert!(matches!(run_res, Err(AgentError::Cancelled)));

    let rows = h
        .tool_repo
        .list_for_conversation(h.conv_id)
        .await
        .expect("list tools");
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|r| r.status != ToolExecutionStatus::Running),
        "cancelling mid-tool left ToolExecutionStatus::Running in SQLite: {rows:?}"
    );
}

#[test]
fn repro_iss013_to_rig_history_excludes_error_and_cancelled_messages() {
    let cid = ConversationId::new();
    let pid = PersonaId::new();
    let mk = |role, status, content: &str| MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role,
        content: content.to_owned(),
        reasoning_content: None,
        status,
        token_count: None,
        created_at: Utc::now(),
    };

    let msgs = vec![
        mk(MessageRole::User, MessageStatus::Completed, "Hi"),
        mk(
            MessageRole::Assistant,
            MessageStatus::Error,
            "agent prompt failed: 500",
        ),
        mk(
            MessageRole::Assistant,
            MessageStatus::Cancelled,
            "partial cancelled",
        ),
        mk(
            MessageRole::Assistant,
            MessageStatus::Streaming,
            "in flight",
        ),
        mk(MessageRole::Assistant, MessageStatus::Completed, "Hello!"),
    ];
    let rig_msgs = to_rig_history(&msgs);
    assert_eq!(
        rig_msgs.len(),
        2,
        "to_rig_history included non-completed messages: {rig_msgs:?}"
    );
}
