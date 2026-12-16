//! Stage B §14 acceptance tests for `ISS-011` and `ISS-013` (`companion-agents`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use companion_agents::tools::calendar::{CalendarCreateEventArgs, CalendarCreateEventTool};
use companion_agents::tools::library::{
    LibraryIngestArgs, LibraryIngestDeferredTool, LibraryListArgs, LibraryListTool,
};
use companion_agents::tools::memory::{
    MemoryRecallArgs, MemoryRecallTool, MemoryStoreArgs, MemoryStoreTool,
};
use companion_agents::tools::signals::{
    SignalsAckArgs, SignalsAcknowledgeTool, SignalsCreateArgs, SignalsCreateTool,
    SignalsListActiveTool, SignalsListArgs, SignalsResolveArgs, SignalsResolveTool,
    SignalsSnoozeArgs, SignalsSnoozeTool,
};
use companion_agents::tools::tasks::{
    TaskCreateArgs, TaskCreateTool, TaskListArgs, TaskListTool, TaskSetStatusArgs,
    TaskSetStatusTool,
};
use companion_agents::{AgentError, build_dreadnought_model, sanitize_args_json};
use companion_calendar::CalendarService;
use companion_core::{
    EngineConfig, EventBus, LibraryFileId, LibraryFileRecord, LibraryFileStatus, PersonaId,
    QuietHoursConfig, SignalScope, SignalSeverity, VoiceMetadata,
};
use companion_engine::DreadnoughtClient;
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_progress::ProgressService;
use companion_signals::SignalService;
use companion_storage::{Database, LibraryRepository, PersonaRepository};
use rig_core::tool::{Tool, ToolContext};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

struct ToolHarness {
    _tmp: TempDir,
    persona_a: PersonaId,
    persona_b: PersonaId,
    memory: EngramMemoryService,
    library: LibraryService,
    lib_repo: LibraryRepository,
    calendar: CalendarService,
    signals: SignalService,
}

async fn setup_tools() -> ToolHarness {
    let tmp = TempDir::new().expect("tmp");
    let lib_dir = tmp.path().join("library");
    std::fs::create_dir_all(&lib_dir).expect("mkdir");
    let db = Database::open(&tmp.path().join("accept_agents.db"), 2_000)
        .await
        .expect("db");
    let bus = EventBus::new(64);
    let p_repo = PersonaRepository::new(db.clone());
    let persona_a = p_repo
        .create_persona(
            "A".into(),
            "Sys A".into(),
            None,
            VoiceMetadata::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .expect("A")
        .id;
    let persona_b = p_repo
        .create_persona(
            "B".into(),
            "Sys B".into(),
            None,
            VoiceMetadata::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .expect("B")
        .id;
    let memory = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let progress = ProgressService::new(500, bus.clone());
    let library = LibraryService::new(lib_dir, &db, memory.clone(), progress, bus.clone());
    let lib_repo = LibraryRepository::new(db.clone());
    let calendar = CalendarService::new(&db, bus.clone());
    let signals = SignalService::new(&db, bus, QuietHoursConfig::default());
    ToolHarness {
        _tmp: tmp,
        persona_a,
        persona_b,
        memory,
        library,
        lib_repo,
        calendar,
        signals,
    }
}

#[test]
fn accept_iss013_sanitize_args_json_redacts_malformed_json() {
    let malformed = r#"{"api_key":"sk-super-secret-value","token":"tok-999""#;
    let out = sanitize_args_json(malformed);
    assert!(!out.contains("sk-super-secret-value"));
    assert!(!out.contains("tok-999"));
    assert_eq!(out, "[REDACTED: malformed JSON args]");
}

#[tokio::test]
async fn accept_iss013_strict_trimmed_case_insensitive_validation_and_actionable_errors() {
    let h = setup_tools().await;
    let mut cx = ToolContext::default();

    // task_create + task_set_status + task_list
    let tc = TaskCreateTool::new(h.calendar.clone());
    let bad_due = tc
        .call(
            &mut cx,
            TaskCreateArgs {
                title: "T1".into(),
                description: String::new(),
                priority: Some(" HIGH ".into()),
                due_at: Some("   ".into()),
            },
        )
        .await
        .expect_err("blank due_at rejected");
    assert_ne!(bad_due.model_feedback(), Some("the tool failed"));

    let created = tc
        .call(
            &mut cx,
            TaskCreateArgs {
                title: "  Valid Task  ".into(),
                description: "  desc  ".into(),
                priority: Some("  CRITICAL ".into()),
                due_at: None,
            },
        )
        .await
        .expect("task_create");
    assert_eq!(created.priority, "critical");

    let ts = TaskSetStatusTool::new(h.calendar.clone());
    let updated = ts
        .call(
            &mut cx,
            TaskSetStatusArgs {
                task_id: created.id.clone(),
                status: "  IN_PROGRESS  ".into(),
            },
        )
        .await
        .expect("task_set_status");
    assert_eq!(updated.status, "in_progress");

    let missing_task = ts
        .call(
            &mut cx,
            TaskSetStatusArgs {
                task_id: companion_core::TaskId::new().to_string(),
                status: "done".into(),
            },
        )
        .await
        .expect_err("missing task");
    assert!(
        missing_task
            .model_feedback()
            .is_some_and(|m| m != "the tool failed" && m.contains("not found"))
    );

    let tl = TaskListTool::new(h.calendar.clone());
    let listed = tl
        .call(
            &mut cx,
            TaskListArgs {
                status: Some("  IN_PROGRESS ".into()),
            },
        )
        .await
        .expect("task_list");
    assert_eq!(listed.len(), 1);
    let bad_tl = tl
        .call(
            &mut cx,
            TaskListArgs {
                status: Some("bogus".into()),
            },
        )
        .await
        .expect_err("invalid task status filter");
    assert!(
        bad_tl
            .model_feedback()
            .is_some_and(|m| m.contains("unsupported status"))
    );

    // calendar_create_event: blank timezone rejected, blank rrule normalized to None
    let cal_t = CalendarCreateEventTool::new(h.calendar.clone());
    let bad_tz = cal_t
        .call(
            &mut cx,
            CalendarCreateEventArgs {
                title: "Ev".into(),
                description: String::new(),
                starts_at: "2026-12-20T10:00:00Z".into(),
                ends_at: "2026-12-20T11:00:00Z".into(),
                timezone: "   ".into(),
                rrule: None,
            },
        )
        .await
        .expect_err("blank tz");
    assert!(
        bad_tz
            .model_feedback()
            .is_some_and(|m| m.contains("timezone"))
    );
    let ev_ok = cal_t
        .call(
            &mut cx,
            CalendarCreateEventArgs {
                title: "Ev".into(),
                description: " notes ".into(),
                starts_at: "2026-12-20T10:00:00Z".into(),
                ends_at: "2026-12-20T11:00:00Z".into(),
                timezone: " UTC ".into(),
                rrule: Some("   ".into()),
            },
        )
        .await
        .expect("blank rrule ok");
    assert_eq!(ev_ok.timezone, "UTC");

    // memory_store + memory_recall
    let ms = MemoryStoreTool::new(h.persona_a, h.memory.clone());
    let stored = ms
        .call(
            &mut cx,
            MemoryStoreArgs {
                text: "  Prefers tea  ".into(),
                tier: Some("  WORKING ".into()),
                category: Some("  pref  ".into()),
            },
        )
        .await
        .expect("memory_store");
    assert_eq!(stored.tier, "working");
    let mr = MemoryRecallTool::new(h.persona_a, h.memory.clone());
    let bad_mr = mr
        .call(
            &mut cx,
            MemoryRecallArgs {
                query: "  ".into(),
                max_results: 5,
            },
        )
        .await
        .expect_err("empty recall query");
    assert!(bad_mr.model_feedback().is_some_and(|m| m.contains("query")));

    // library_list + library_ingest_deferred
    let now = Utc::now();
    h.lib_repo
        .upsert_file(&LibraryFileRecord {
            id: LibraryFileId::new(),
            rel_path: "note.txt".into(),
            size_bytes: 10,
            mtime_ns: 1,
            content_hash: None,
            extension: "txt".into(),
            status: LibraryFileStatus::Deferred,
            deferred_until: None,
            declined_at: None,
            chunk_count: 0,
            last_error: None,
            updated_at: now,
        })
        .await
        .expect("upsert");
    let ll = LibraryListTool::new(h.library.clone());
    let def_files = ll
        .call(
            &mut cx,
            LibraryListArgs {
                status: Some("  DeFeRrEd ".into()),
            },
        )
        .await
        .expect("library_list");
    assert_eq!(def_files.len(), 1);
    assert!(
        ll.call(
            &mut cx,
            LibraryListArgs {
                status: Some("bad".into())
            }
        )
        .await
        .is_err()
    );
    let li = LibraryIngestDeferredTool::new(h.persona_a, h.library.clone());
    let missing_lib = li
        .call(
            &mut cx,
            LibraryIngestArgs {
                rel_path: "missing.txt".into(),
            },
        )
        .await
        .expect_err("missing file");
    assert_ne!(missing_lib.model_feedback(), Some("the tool failed"));

    // signals_list_active + cross-persona ack/snooze/resolve + signals_create toast_sink
    let private_b = h
        .signals
        .create_custom(
            SignalScope::Persona(h.persona_b),
            "B".into(),
            "B".into(),
            SignalSeverity::Advisory,
            None,
            "test",
        )
        .await
        .expect("b")
        .signal
        .expect("signal");
    let bl = SignalsListActiveTool::new(h.persona_a, h.signals.clone());
    assert!(
        bl.call(
            &mut cx,
            SignalsListArgs {
                scope: Some("  PERSONA ".into()),
                min_severity: Some(" ADVISORY ".into()),
                limit: 10,
            },
        )
        .await
        .is_ok()
    );
    assert!(
        bl.call(
            &mut cx,
            SignalsListArgs {
                scope: Some("other".into()),
                min_severity: None,
                limit: 10,
            },
        )
        .await
        .is_err()
    );

    let ack_a = SignalsAcknowledgeTool::with_persona(h.persona_a, h.signals.clone());
    let snz_a = SignalsSnoozeTool::with_persona(h.persona_a, h.signals.clone());
    let res_a = SignalsResolveTool::with_persona(h.persona_a, h.signals.clone());
    assert!(
        ack_a
            .call(
                &mut cx,
                SignalsAckArgs {
                    signal_id: private_b.id.to_string(),
                    note: None
                }
            )
            .await
            .is_err()
    );
    assert!(
        snz_a
            .call(
                &mut cx,
                SignalsSnoozeArgs {
                    signal_id: private_b.id.to_string(),
                    duration_minutes: 5
                }
            )
            .await
            .is_err()
    );
    assert!(
        res_a
            .call(
                &mut cx,
                SignalsResolveArgs {
                    signal_id: companion_core::SignalId::new().to_string(),
                    resolution_note: None,
                },
            )
            .await
            .is_err()
    );

    let sink = Arc::new(std::sync::Mutex::new(Vec::new()));
    let bc = SignalsCreateTool::with_toast_sink(h.persona_a, h.signals.clone(), Arc::clone(&sink));
    let bc_out = bc
        .call(
            &mut cx,
            SignalsCreateArgs {
                title: "  Urgent Alert  ".into(),
                summary: "  Check now ".into(),
                severity: Some("  CRITICAL ".into()),
                expires_in_minutes: Some(30),
            },
        )
        .await
        .expect("signals_create");
    assert!(bc_out.created);
    assert_eq!(sink.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn accept_iss011_blank_model_override_discovers_and_cancel_aborts_discovery() {
    let models_hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&models_hits);
    let app = Router::new()
        .route(
            "/v1/models",
            get(move || {
                let h = Arc::clone(&hits_c);
                async move {
                    let n = h.fetch_add(1, Ordering::SeqCst);
                    if n > 0 {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    Json(json!({"object":"list","data":[{"id":"  discovered-model  "}]}))
                }
            }),
        )
        .route("/v1/chat/completions", post(|| async { Json(Value::Null) }));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = DreadnoughtClient::new(EngineConfig {
        base_url: format!("http://{addr}/v1"),
        model_id: Some("   ".to_owned()),
        ..Default::default()
    })
    .expect("client");

    let (_model, resolved) = build_dreadnought_model(&client, Some("  "), CancellationToken::new())
        .await
        .expect("blank model_override must auto-discover");
    assert_eq!(resolved, "discovered-model");

    let cancel = CancellationToken::new();
    let cancel_c = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        cancel_c.cancel();
    });
    let err = match build_dreadnought_model(&client, None, cancel).await {
        Ok(_) => panic!("cancelled discovery must fail"),
        Err(e) => e,
    };
    assert!(matches!(err, AgentError::Cancelled), "got {err:?}");
}
