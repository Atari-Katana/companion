//! Integration tests for bounded Rig agent execution, SQLite/Engram mutations, permission gates, and declined library locks.
//!
//! Tests run against an embedded Axum mock OpenAI Chat Completions server implementing multi-turn `tool_calls`.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use dreadnought_agents::{
    AgentDefinition, AgentExecutionService, AgentServices, sanitize_args_json,
};
use dreadnought_beacons::BeaconService;
use dreadnought_calendar::CalendarService;
use dreadnought_core::{
    ConversationId, EngineConfig, EventBus, LibraryFileRecord, LibraryFileStatus, MessageId,
    MessageRecord, MessageRole, MessageStatus, PersonaId, QuietHoursConfig, TaskStatus,
    VoiceMetadata,
};
use dreadnought_engine::DreadnoughtClient;
use dreadnought_library::LibraryService;
use dreadnought_memory::EngramMemoryService;
use dreadnought_progress::ProgressService;
use dreadnought_storage::{
    ChatRepository, Database, LibraryRepository, PersonaRepository, ToolRepository,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct MockState {
    step: Arc<AtomicUsize>,
    scenario: Scenario,
}

#[derive(Clone, Copy)]
enum Scenario {
    CreateTaskAndStoreMemory,
    AttemptDeclinedIngest,
    ForbiddenToolDenied,
}

async fn models_handler() -> Json<Value> {
    Json(json!({
        "object": "list",
        "data": [{ "id": "qwen3.5-9b-nvfp4", "object": "model" }]
    }))
}

async fn chat_handler(State(state): State<MockState>, Json(_req): Json<Value>) -> Json<Value> {
    let n = state.step.fetch_add(1, Ordering::SeqCst);
    match state.scenario {
        Scenario::CreateTaskAndStoreMemory => match n {
            0 => Json(json!({
                "id": "chatcmpl-1",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "call_task_1",
                            "type": "function",
                            "function": {
                                "name": "task_create",
                                "arguments": "{\"title\":\"Audit Rig tool pipeline\",\"priority\":\"high\"}"
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            })),
            1 => Json(json!({
                "id": "chatcmpl-2",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "call_mem_1",
                            "type": "function",
                            "function": {
                                "name": "memory_store",
                                "arguments": "{\"text\":\"User scheduled an audit of the Rig tool pipeline.\"}"
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            })),
            _ => Json(json!({
                "id": "chatcmpl-3",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "Created the high-priority task and stored it in persona memory."
                    },
                    "finish_reason": "stop"
                }]
            })),
        },
        Scenario::AttemptDeclinedIngest => match n {
            0 => Json(json!({
                "id": "chatcmpl-d1",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "call_ing_1",
                            "type": "function",
                            "function": {
                                "name": "library_ingest_deferred",
                                "arguments": "{\"rel_path\":\"secret_declined.txt\"}"
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            })),
            _ => Json(json!({
                "id": "chatcmpl-d2",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "Refused ingestion because the file was permanently declined."
                    },
                    "finish_reason": "stop"
                }]
            })),
        },
        Scenario::ForbiddenToolDenied => match n {
            0 => Json(json!({
                "id": "chatcmpl-f1",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{
                            "id": "call_forbid_1",
                            "type": "function",
                            "function": {
                                "name": "task_create",
                                "arguments": "{\"title\":\"Should be blocked\"}"
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            })),
            _ => Json(json!({
                "id": "chatcmpl-f2",
                "object": "chat.completion",
                "model": "qwen3.5-9b-nvfp4",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "Tool execution was denied by policy."
                    },
                    "finish_reason": "stop"
                }]
            })),
        },
    }
}

async fn spawn_mock_server(scenario: Scenario) -> String {
    let state = MockState {
        step: Arc::new(AtomicUsize::new(0)),
        scenario,
    };
    let app = Router::new()
        .route("/v1/models", get(models_handler))
        .route("/v1/chat/completions", post(chat_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

struct TestHarness {
    _tmp: TempDir,
    db: Database,
    persona_id: PersonaId,
    message_id: MessageId,
    services: AgentServices,
    calendar: CalendarService,
    memory: EngramMemoryService,
    lib_repo: LibraryRepository,
    tool_repo: ToolRepository,
}

async fn setup_harness() -> TestHarness {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("agents.db");
    let db = Database::open(&db_path, 2_000).await.expect("open db");
    let bus = EventBus::new(64);
    let chat_repo = ChatRepository::new(db.clone());
    let persona_repo = PersonaRepository::new(db.clone());
    let persona_id = persona_repo
        .create_persona(
            "AgentTester".to_owned(),
            "You test tools.".to_owned(),
            None,
            VoiceMetadata::default(),
            [0.0, 0.0, 0.0],
            0.05,
        )
        .await
        .expect("create persona")
        .id;
    let conv = chat_repo
        .create_conversation(persona_id, "Agent Test")
        .await
        .expect("create conv");
    let msg = MessageRecord {
        id: MessageId::new(),
        conversation_id: conv.id,
        persona_id,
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
    let library = LibraryService::new(
        tmp.path().join("library"),
        &db,
        memory.clone(),
        progress,
        bus.clone(),
    );
    let calendar = CalendarService::new(&db, bus.clone());
    let beacons = BeaconService::new(&db, bus, QuietHoursConfig::default());
    let tool_repo = ToolRepository::new(db.clone());
    let lib_repo = LibraryRepository::new(db.clone());

    let services = AgentServices {
        persona_id,
        memory: memory.clone(),
        library,
        calendar: calendar.clone(),
        beacons,
        tool_repo: tool_repo.clone(),
        updates_tx: None,
    };

    TestHarness {
        _tmp: tmp,
        db,
        persona_id,
        message_id: msg.id,
        services,
        calendar,
        memory,
        lib_repo,
        tool_repo,
    }
}

#[tokio::test]
async fn multi_turn_agent_mutates_sqlite_and_engram() {
    let base_url = spawn_mock_server(Scenario::CreateTaskAndStoreMemory).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url,
        ..EngineConfig::default()
    })
    .expect("client");
    let h = setup_harness().await;

    let result = AgentExecutionService::run_turn(
        &client,
        &AgentDefinition::default(),
        &h.services,
        Vec::new(),
        "Please create a task and remember this.",
        h.message_id,
        CancellationToken::new(),
    )
    .await
    .expect("agent turn");

    assert!(result.final_text.contains("Created the high-priority task"));
    assert_eq!(result.tool_executions.len(), 2);
    assert_eq!(result.tool_executions[0].tool_name, "task_create");
    assert_eq!(result.tool_executions[1].tool_name, "memory_store");

    let tasks = h.calendar.list_tasks().await.expect("tasks");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Audit Rig tool pipeline");
    assert_eq!(tasks[0].status, TaskStatus::Todo);

    let facts = h
        .memory
        .recall_for_turn(h.persona_id, "Rig tool pipeline", 5)
        .await
        .expect("recall");
    assert!(!facts.is_empty());

    let conv_id: ConversationId = dreadnought_storage::ChatRepository::new(h.db.clone())
        .list_conversations(h.persona_id)
        .await
        .expect("convs")[0]
        .id;
    let persisted_tools = h
        .tool_repo
        .list_for_conversation(conv_id)
        .await
        .expect("tools");
    assert_eq!(persisted_tools.len(), 2);
}

#[tokio::test]
async fn agent_refuses_declined_library_ingestion_without_swallowing_error() {
    let base_url = spawn_mock_server(Scenario::AttemptDeclinedIngest).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url,
        ..EngineConfig::default()
    })
    .expect("client");
    let h = setup_harness().await;

    let now = Utc::now();
    h.lib_repo
        .upsert_file(&LibraryFileRecord {
            id: dreadnought_core::LibraryFileId::new(),
            rel_path: "secret_declined.txt".to_owned(),
            size_bytes: 42,
            mtime_ns: 1,
            content_hash: None,
            extension: "txt".to_owned(),
            status: LibraryFileStatus::Declined,
            deferred_until: None,
            declined_at: Some(now),
            chunk_count: 0,
            last_error: None,
            updated_at: now,
        })
        .await
        .expect("insert declined");

    let res = AgentExecutionService::run_turn(
        &client,
        &AgentDefinition::default(),
        &h.services,
        Vec::new(),
        "Ingest secret_declined.txt please.",
        h.message_id,
        CancellationToken::new(),
    )
    .await
    .expect("run completes cleanly reporting refusal");

    assert_eq!(res.tool_executions.len(), 1);
    assert_eq!(
        res.tool_executions[0].status,
        dreadnought_core::ToolExecutionStatus::Denied
    );
    assert!(
        res.tool_executions[0]
            .error_text
            .as_deref()
            .unwrap_or_default()
            .contains("declined")
    );
}

#[tokio::test]
async fn permission_hook_blocks_disallowed_tool_and_redacts_secrets() {
    let redacted = sanitize_args_json(r#"{"api_key":"sk-12345","query":"hello"}"#);
    assert!(redacted.contains("[REDACTED]"));
    assert!(!redacted.contains("sk-12345"));

    let base_url = spawn_mock_server(Scenario::ForbiddenToolDenied).await;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url,
        ..EngineConfig::default()
    })
    .expect("client");
    let h = setup_harness().await;

    let def = AgentDefinition {
        allowed_tools: HashSet::from(["memory_recall".to_owned()]),
        ..AgentDefinition::default()
    };
    let res = AgentExecutionService::run_turn(
        &client,
        &def,
        &h.services,
        Vec::new(),
        "Create a task.",
        h.message_id,
        CancellationToken::new(),
    )
    .await
    .expect("agent handles denial");

    assert_eq!(res.tool_executions.len(), 1);
    assert_eq!(
        res.tool_executions[0].status,
        dreadnought_core::ToolExecutionStatus::Denied
    );
    assert!(h.calendar.list_tasks().await.expect("tasks").is_empty());
}
