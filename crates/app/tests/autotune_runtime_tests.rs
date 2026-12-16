use companion::AppRuntime;
use companion_core::AppConfig;
use companion_core::tuning::{current_tuning, reset_tuning};

#[test]
fn runtime_registers_5_heartbeat_autotuner_and_restores_saved_profile() {
    reset_tuning();
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = AppConfig::default();
    cfg.storage.database_path = tmp.path().join("autotune.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (runtime, _bridge) = AppRuntime::start(cfg.clone()).expect("start runtime 1");
    let stats_rx = runtime.heartbeat().diagnostics();
    let diag = stats_rx.borrow().clone();
    assert!(
        diag.subscribers
            .iter()
            .any(|s| s.id == "companion_autotuner"),
        "expected companion_autotuner registered on HeartbeatService"
    );

    // Run a cycle and verify persisted profile reloads cleanly after restart.
    let tuner = runtime.autotuner();
    let rep = tuner.run_cycle(5);
    assert_eq!(rep.cycle, 1);
    let saved_json = current_tuning().to_json().expect("serialize profile");
    let repo_clone = runtime.repo().clone();
    runtime.block_on(async move {
        repo_clone
            .set_app_state("autotune_profile", &saved_json)
            .await
            .expect("save autotune profile");
    });
    let expected_threads = current_tuning().memory.bge_max_threads;
    runtime.shutdown();

    reset_tuning();
    let (runtime2, _bridge2) = AppRuntime::start(cfg.clone()).expect("start runtime 2");
    assert_eq!(current_tuning().memory.bge_max_threads, expected_threads);
    runtime2.shutdown();

    // Verify legacy v0 corrupted autotune_profile auto-heals and stale 'streaming' rows become 'cancelled'.
    let rt_hl = tokio::runtime::Runtime::new().unwrap();
    let pid = rt_hl.block_on(async {
        let db = companion_storage::Database::open(&cfg.storage.database_path, 5000).await.unwrap();
        let repo = companion_storage::ChatRepository::new(db.clone());
        let p = repo.list_conversations(companion_core::PersonaId::new()).await;
        let _ = p;
        let p_row = sqlx_query_active(&db).await;
        repo.set_app_state(
            "autotune_profile",
            r#"{"engine":{"chat_temperature":1.15,"chat_frequency_penalty":0.8},"pipeline":{"post_turn_extract_enabled":false}}"#,
        )
        .await
        .unwrap();
        let mid = companion_core::MessageId::new();
        let msg = companion_core::MessageRecord {
            id: mid,
            conversation_id: p_row.1,
            persona_id: p_row.0,
            role: companion_core::MessageRole::Assistant,
            content: String::new(),
            reasoning_content: None,
            status: companion_core::MessageStatus::Streaming,
            token_count: None,
            created_at: chrono::Utc::now(),
        };
        repo.insert_message(&msg).await.unwrap();
        db.close().await;
        (p_row.1, mid)
    });

    let (runtime3, _bridge3) = AppRuntime::start(cfg).expect("start runtime 3");
    assert!((current_tuning().engine.chat_frequency_penalty - 0.0).abs() < 1e-6);
    assert!(current_tuning().pipeline.post_turn_extract_enabled);
    assert_eq!(
        current_tuning().profile_version,
        companion_core::tuning::CURRENT_PROFILE_VERSION
    );
    let msgs = runtime3
        .block_on(runtime3.repo().list_messages(pid.0))
        .unwrap();
    let reconciled = msgs
        .into_iter()
        .find(|m| m.id == pid.1)
        .expect("msg exists");
    assert_eq!(reconciled.status, companion_core::MessageStatus::Cancelled);
    runtime3.shutdown();
    reset_tuning();
}

#[derive(Debug)]
struct LiveTurnStats {
    ttft_ms: f64,
    decode_tok_s: f64,
    tokens: u32,
    content: String,
}

fn has_repeated_trigram(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() < 15 {
        return false;
    }
    let mut counts: std::collections::HashMap<(&str, &str, &str), usize> =
        std::collections::HashMap::new();
    for win in words.windows(3) {
        let count = counts.entry((win[0], win[1], win[2])).or_insert(0);
        *count += 1;
        if *count >= 5 {
            return true;
        }
    }
    false
}

fn live_server_url() -> String {
    std::env::var("DREADNOUGHT_URL").unwrap_or_else(|_| "http://127.0.0.1:1337".to_owned())
}

async fn wait_ready_for_chat(
    rx: &mut tokio::sync::mpsc::Receiver<companion_ui::UiEvent>,
) -> companion_core::ConversationId {
    use companion_core::EngineHealthState;
    use companion_ui::UiEvent;
    let (mut cid, mut healthy) = (None, false);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
        if let Ok(Some(ev)) =
            tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv()).await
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
    assert!(healthy, "expected Healthy Dreadnought status");
    cid.expect("expected initial Hydrated conversation")
}

async fn new_live_conversation(
    cmd_tx: &tokio::sync::mpsc::Sender<companion_ui::UiCommand>,
    rx: &mut tokio::sync::mpsc::Receiver<companion_ui::UiEvent>,
    prev: companion_core::ConversationId,
) -> companion_core::ConversationId {
    use companion_ui::{UiCommand, UiEvent};
    cmd_tx
        .send(UiCommand::NewConversation)
        .await
        .expect("send NewConversation");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(UiEvent::Hydrated {
            active_conversation,
            ..
        })) = tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await
            && active_conversation != prev
        {
            return active_conversation;
        }
    }
    panic!("timed out waiting for NewConversation Hydrated");
}

async fn run_live_turn(
    cmd_tx: &tokio::sync::mpsc::Sender<companion_ui::UiCommand>,
    rx: &mut tokio::sync::mpsc::Receiver<companion_ui::UiEvent>,
    cid: companion_core::ConversationId,
    prompt: &str,
) -> LiveTurnStats {
    use companion_ui::{UiCommand, UiEvent};
    let start = std::time::Instant::now();
    cmd_tx
        .send(UiCommand::SendMessage {
            conversation_id: cid,
            text: prompt.to_owned(),
        })
        .await
        .expect("send SendMessage");

    let (mut first, mut chunks, mut tok, mut finished) = (None, 0_u32, None, false);
    let (mut content, mut reasoning) = (String::new(), String::new());
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    while tokio::time::Instant::now() < deadline {
        let ev = tokio::time::timeout(std::time::Duration::from_secs(45), rx.recv())
            .await
            .expect("timeout waiting for UiEvent")
            .expect("event channel closed");
        match ev {
            UiEvent::StreamContentDelta { delta, .. } => {
                if first.is_none() {
                    first = Some(std::time::Instant::now());
                }
                chunks += 1;
                content.push_str(&delta);
            }
            UiEvent::StreamReasoningDelta { delta, .. } => {
                if first.is_none() {
                    first = Some(std::time::Instant::now());
                }
                chunks += 1;
                reasoning.push_str(&delta);
            }
            UiEvent::StreamFinished { token_count, .. } => {
                tok = token_count;
                finished = true;
                break;
            }
            UiEvent::StreamCancelled { .. } => {
                let c_head: String = content.chars().take(300).collect();
                let r_head: String = reasoning.chars().take(300).collect();
                panic!(
                    "StreamCancelled on live turn (chunks={chunks}, tok={tok:?}, content_head={c_head:?}, reasoning_head={r_head:?})"
                );
            }
            UiEvent::StreamError { error, .. } => panic!("StreamError on live turn: {error}"),
            _ => {}
        }
    }

    let total_s = start.elapsed().as_secs_f64().max(1e-6);
    let ttft_s = first
        .map_or(total_s, |t| t.duration_since(start).as_secs_f64())
        .max(1e-6);
    let decode_s = (total_s - ttft_s).max(1e-4);
    let tokens = tok.unwrap_or(chunks).max(1);
    let c_head: String = content.chars().take(300).collect();
    let r_head: String = reasoning.chars().take(300).collect();
    let diag = format!(
        "chunks={chunks} tok={tok:?} finished={finished} total_s={total_s:.2} content_len={} reasoning_len={} content_head={c_head:?} reasoning_head={r_head:?}",
        content.len(),
        reasoning.len()
    );
    let trimmed = content.trim();
    assert!(
        !trimmed.is_empty(),
        "turn content must not be empty ({diag})"
    );
    assert!(
        !content.starts_with("\n\n"),
        "turn content should not start with double newline ({diag})"
    );
    assert!(
        content.chars().filter(|&c| c == '\u{FFFD}').count() < 6,
        "turn content contains excessive U+FFFD corruption ({diag})"
    );
    assert!(
        !has_repeated_trigram(&content),
        "turn content degenerated into repeated trigram loop ({diag})"
    );

    LiveTurnStats {
        ttft_ms: ttft_s * 1000.0,
        decode_tok_s: f64::from(tokens.saturating_sub(1).max(1)) / decode_s,
        tokens,
        content,
    }
}

fn assert_safe_tuning_v2() {
    let cfg = current_tuning();
    assert_eq!(
        cfg.profile_version,
        companion_core::tuning::CURRENT_PROFILE_VERSION
    );
    assert!((cfg.engine.chat_temperature - 0.7).abs() < 1e-6);
    assert!((cfg.engine.chat_presence_penalty - 0.15).abs() < 1e-6);
    assert!((cfg.engine.chat_frequency_penalty - 0.0).abs() < 1e-6);
    assert!(cfg.pipeline.post_turn_extract_enabled);
    assert!(cfg.emotion.appraisal_enabled);
}

fn query_sqlite_line(db_path: &std::path::Path, sql: &str) -> String {
    let out = std::process::Command::new("sqlite3")
        .arg(db_path)
        .arg(sql)
        .output()
        .expect("execute sqlite3");
    assert!(
        out.status.success(),
        "sqlite3 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
#[ignore = "Requires live Dreadnought inference-serve on DREADNOUGHT_URL (default http://127.0.0.1:1337)"]
fn live_chat_subsystem_soak_and_db_heal() {
    let url = live_server_url();

    // Part A: Fresh DB, 9 turns across 2 conversations + autotuner soak
    reset_tuning();
    let tmp_a = tempfile::tempdir().expect("tempdir A");
    let mut cfg_a = AppConfig::default();
    cfg_a.engine.base_url = url.clone();
    cfg_a.storage.database_path = tmp_a.path().join("live_soak.db");
    cfg_a.typography.fonts_dir = tmp_a.path().join("fonts");
    cfg_a.library_dir = tmp_a.path().join("library");

    let (rt_a, mut bridge_a) = AppRuntime::start(cfg_a).expect("start Part A runtime");
    let mut event_rx_a = bridge_a.event_rx.take().expect("event_rx A");
    let pid_a = rt_a.persona_manager().active_snapshot().persona.id;
    let t1_prompts = [
        "Hello! What is your name?",
        "What is one key benefit of SQLite WAL mode? Answer in one sentence.",
        "My name is David Jackson and I am writing a Rust desktop app called Companion.",
    ];
    let t2_prompts = [
        "Do you remember my name and what app I am building?",
        "Write a one-line Rust expression to sum a slice `xs: &[i32]`.",
    ];

    let mut conv1 = rt_a.block_on(wait_ready_for_chat(&mut event_rx_a));
    for (idx, prompt) in t1_prompts.iter().enumerate() {
        let stats = rt_a.block_on(run_live_turn(
            &bridge_a.cmd_tx,
            &mut event_rx_a,
            conv1,
            prompt,
        ));
        let preview: String = stats.content.chars().take(140).collect();
        println!(
            "[Part A T{}] ttft={:.1}ms tok/s={:.1} tokens={} preview={preview:?}",
            idx + 1,
            stats.ttft_ms,
            stats.decode_tok_s,
            stats.tokens
        );
    }

    let soak_start = std::time::Instant::now();
    let mut facts_a = Vec::new();
    while soak_start.elapsed() < std::time::Duration::from_secs(45) {
        while event_rx_a.try_recv().is_ok() {}
        facts_a = rt_a
            .block_on(rt_a.memory().list_persona_facts(pid_a))
            .expect("list Part A facts");
        if soak_start.elapsed() >= std::time::Duration::from_secs(11) && !facts_a.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert_safe_tuning_v2();
    let fact_texts: Vec<&str> = facts_a.iter().map(|f| f.text.as_str()).collect();
    println!(
        "[Part A] persisted_facts={} facts={fact_texts:?}",
        facts_a.len()
    );
    assert!(
        !facts_a.is_empty(),
        "expected Part A post-turn Engram extraction to persist >= 1 fact"
    );

    conv1 = rt_a.block_on(new_live_conversation(
        &bridge_a.cmd_tx,
        &mut event_rx_a,
        conv1,
    ));
    for (idx, prompt) in t2_prompts.iter().enumerate() {
        let stats = rt_a.block_on(run_live_turn(
            &bridge_a.cmd_tx,
            &mut event_rx_a,
            conv1,
            prompt,
        ));
        if idx == 0 {
            assert!(
                stats.content.to_ascii_lowercase().contains("david"),
                "expected cross-thread recall of David, got: {}",
                stats.content
            );
        }
        let preview: String = stats.content.chars().take(140).collect();
        println!(
            "[Part A T{}] ttft={:.1}ms tok/s={:.1} tokens={} preview={preview:?}",
            idx + 4,
            stats.ttft_ms,
            stats.decode_tok_s,
            stats.tokens
        );
    }
    rt_a.shutdown();

    // Part B: Temp copy of user's real ~/.local/share/companion/companion.db auto-heal verification
    reset_tuning();
    let home = std::env::var("HOME").expect("HOME env");
    let src_db = std::path::PathBuf::from(home).join(".local/share/companion/companion.db");
    assert!(
        src_db.exists(),
        "expected real companion.db at {}",
        src_db.display()
    );

    let tmp_b = tempfile::tempdir().expect("tempdir B");
    let dst_db = tmp_b.path().join("companion_heal.db");
    std::fs::copy(&src_db, &dst_db).expect("copy companion.db");
    for suffix in ["-wal", "-shm"] {
        let s = std::path::PathBuf::from(format!("{}{suffix}", src_db.display()));
        if s.exists() {
            let d = std::path::PathBuf::from(format!("{}{suffix}", dst_db.display()));
            std::fs::copy(&s, &d).expect("copy WAL/SHM sidecar");
        }
    }

    let mut cfg_b = AppConfig::default();
    cfg_b.engine.base_url = url;
    cfg_b.storage.database_path = dst_db.clone();
    cfg_b.typography.fonts_dir = tmp_b.path().join("fonts");
    cfg_b.library_dir = tmp_b.path().join("library");

    let (rt_b, mut bridge_b) = AppRuntime::start(cfg_b).expect("start Part B runtime");
    let mut event_rx_b = bridge_b.event_rx.take().expect("event_rx B");
    let cid_b = rt_b.block_on(wait_ready_for_chat(&mut event_rx_b));
    assert_safe_tuning_v2();

    let streaming_cnt = query_sqlite_line(
        &dst_db,
        "SELECT COUNT(*) FROM messages WHERE status = 'streaming';",
    );
    assert_eq!(streaming_cnt, "0", "expected zero stale streaming messages");

    let vec_summary = query_sqlite_line(
        &dst_db,
        "SELECT COUNT(*) || '|' || MIN(length(embedding_blob)) || '|' || MAX(length(embedding_blob)) FROM engram_vectors;",
    );
    let parts: Vec<&str> = vec_summary.split('|').collect();
    assert_eq!(
        parts.len(),
        3,
        "unexpected engram_vectors summary: {vec_summary}"
    );
    let vec_count: usize = parts[0].parse().expect("count");
    let vec_min: usize = parts[1].parse().expect("min len");
    let vec_max: usize = parts[2].parse().expect("max len");
    assert!(vec_count >= 4, "expected >=4 vectors, got {vec_count}");
    assert_eq!(vec_min, 384 * 4, "expected 384-dim f32 blobs");
    assert_eq!(vec_max, 384 * 4, "expected 384-dim f32 blobs");

    let fresh_cid = rt_b.block_on(new_live_conversation(
        &bridge_b.cmd_tx,
        &mut event_rx_b,
        cid_b,
    ));
    let recall_stats = rt_b.block_on(run_live_turn(
        &bridge_b.cmd_tx,
        &mut event_rx_b,
        fresh_cid,
        "Do you remember my name?",
    ));
    assert!(
        recall_stats.content.to_ascii_lowercase().contains("david"),
        "expected healed real DB to recall David, got: {}",
        recall_stats.content
    );
    println!(
        "[Part B Heal] streaming_cnt={streaming_cnt} vectors={vec_summary} recall_ttft={:.1}ms tok/s={:.1} reply={:?}",
        recall_stats.ttft_ms, recall_stats.decode_tok_s, recall_stats.content
    );

    rt_b.shutdown();
    reset_tuning();
}

async fn sqlx_query_active(
    db: &companion_storage::Database,
) -> (companion_core::PersonaId, companion_core::ConversationId) {
    let row = companion_storage::PersonaRepository::new(db.clone())
        .list_personas()
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let conv = companion_storage::ChatRepository::new(db.clone())
        .list_conversations(row.id)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    (row.id, conv.id)
}
