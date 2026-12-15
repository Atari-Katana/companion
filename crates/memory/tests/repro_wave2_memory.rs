//! Pre-fix reproduction tests for Wave 2B (`ISS-014` & `ISS-015` in `companion-memory`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use companion_core::{EngineConfig, EventBus, PersonaId};
use companion_engine::DreadnoughtClient;
use companion_memory::{
    DeterministicLexicalEmbedder, DreadnoughtLlmAdapter, EngramMemoryService,
    ScopedSqliteVectorStore,
};
use companion_storage::Database;
use engram::{
    FactId, LlmClient, MemoryError, MemoryTier, Scope, SqliteFactStore, VectorFilter, VectorStore,
};
use sqlx::Row;

struct CountingMockLlm {
    calls: AtomicUsize,
}

#[async_trait]
impl LlmClient for CountingMockLlm {
    async fn complete(&self, _system: &str, _user: &str) -> Result<String, MemoryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok("ok".to_owned())
    }

    async fn structured_output(
        &self,
        _system: &str,
        _user: &str,
    ) -> Result<serde_json::Value, MemoryError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(serde_json::json!({
            "summaries": [format!("Consolidated summary batch #{n}")]
        }))
    }
}

fn spawn_one_shot_http_json(content: String) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock listener");
    let addr = listener.local_addr().expect("local addr");
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0_u8; 8192];
            let _ = stream.read(&mut buf);
            let body = serde_json::json!({
                "id": "chatcmpl-repro",
                "model": "mock-model",
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": content
                    },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 12 }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}")
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

#[tokio::test]
async fn repro_iss014_list_persona_facts_truncates_at_50_when_60_stored() {
    let db = Database::open_in_memory().await.expect("open db");
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open memory");
    let pid = PersonaId::new();

    for i in 0..60 {
        svc.store_fact(
            pid,
            &format!("Persona fact #{i}: topic alpha_{i} beta_{i}"),
            MemoryTier::Conversation,
            Some("preference"),
            Some("test"),
        )
        .await
        .expect("store fact");
    }

    let facts = svc.list_persona_facts(pid).await.expect("list facts");
    assert_eq!(
        facts.len(),
        60,
        "list_persona_facts truncated stored facts (expected 60, got {})",
        facts.len()
    );
}

#[tokio::test]
async fn repro_iss014_consolidate_persona_twice_must_not_duplicate_knowledge_summaries() {
    let db = Database::open_in_memory().await.expect("open db");
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open memory");
    let pid = PersonaId::new();

    // Use lexically distinct facts so op_dedup does not merge them below 25.
    let topics = [
        "astronomy",
        "botany",
        "cryptography",
        "dinosaurs",
        "economics",
        "forestry",
        "geology",
        "hydrology",
        "immunology",
        "jazz",
        "kinematics",
        "linguistics",
        "metallurgy",
        "neurology",
        "optics",
        "paleontology",
        "quantum",
        "robotics",
        "seismology",
        "thermodynamics",
        "urbanism",
        "virology",
        "weaving",
        "xenobiology",
        "yachting",
        "zoology",
    ];
    for (i, topic) in topics.iter().enumerate() {
        svc.store_fact(
            pid,
            &format!("User discussed {topic} project milestone number {i}"),
            MemoryTier::Conversation,
            Some("chat"),
            Some("conv:repro"),
        )
        .await
        .expect("store conversation fact");
    }

    let llm = Arc::new(CountingMockLlm {
        calls: AtomicUsize::new(0),
    });

    let first = svc
        .consolidate_persona(pid, Some(llm.as_ref()))
        .await
        .expect("first consolidate");
    assert!(
        first.facts_summarized > 0,
        "first run should summarize >=25 facts"
    );
    let knowledge_after_first = svc
        .list_persona_facts(pid)
        .await
        .expect("list after first")
        .into_iter()
        .filter(|f| f.tier == MemoryTier::Knowledge)
        .count();

    let second = svc
        .consolidate_persona(pid, Some(llm.as_ref()))
        .await
        .expect("second consolidate");
    let knowledge_after_second = svc
        .list_persona_facts(pid)
        .await
        .expect("list after second")
        .into_iter()
        .filter(|f| f.tier == MemoryTier::Knowledge)
        .count();

    assert_eq!(
        second.facts_summarized, 0,
        "second consolidate_persona duplicated Knowledge summaries (summarized={})",
        second.facts_summarized
    );
    assert_eq!(
        knowledge_after_second, knowledge_after_first,
        "Knowledge count grew on repeated consolidation: {} -> {}",
        knowledge_after_first, knowledge_after_second
    );
}

#[tokio::test]
async fn repro_iss015_dreadnought_llm_adapter_handles_uppercase_json_fence_and_prose() {
    let url_upper =
        spawn_one_shot_http_json("```JSON\n{\"facts\":[\"likes rust\"]}\n```".to_owned());
    let client_upper = DreadnoughtClient::new(EngineConfig {
        base_url: url_upper,
        ..Default::default()
    })
    .expect("client upper");
    let adapter_upper = DreadnoughtLlmAdapter::new(client_upper, None);
    let parsed_upper = adapter_upper
        .structured_output("sys", "usr")
        .await
        .expect("structured_output must parse uppercase ```JSON fence");
    assert_eq!(parsed_upper["facts"][0], "likes rust");

    let url_prose = spawn_one_shot_http_json(
        "Sure! Here is the extracted JSON payload:\n{\"facts\":[\"lives in Berlin\"]}\nLet me know if you need more."
            .to_owned(),
    );
    let client_prose = DreadnoughtClient::new(EngineConfig {
        base_url: url_prose,
        ..Default::default()
    })
    .expect("client prose");
    let adapter_prose = DreadnoughtLlmAdapter::new(client_prose, None);
    let parsed_prose = adapter_prose
        .structured_output("sys", "usr")
        .await
        .expect("structured_output must parse JSON wrapped in prose");
    assert_eq!(parsed_prose["facts"][0], "lives in Berlin");
}

#[tokio::test]
async fn repro_iss015_format_recalled_context_skips_oversized_first_fact_instead_of_breaking() {
    let db = Database::open_in_memory().await.expect("open db");
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .expect("open memory");
    let pid = PersonaId::new();

    svc.store_fact(
        pid,
        &"OVERSIZED_CHUNK ".repeat(40),
        MemoryTier::Knowledge,
        Some("library"),
        Some("library:big.md#chunk:0"),
    )
    .await
    .expect("store big");
    svc.store_fact(
        pid,
        "User loves Rust.",
        MemoryTier::Knowledge,
        Some("preference"),
        Some("memory"),
    )
    .await
    .expect("store small");

    let mut facts = svc.list_persona_facts(pid).await.expect("list");
    // Ensure oversized fact is at index 0.
    facts.sort_by_key(|a| std::cmp::Reverse(a.text.len()));
    assert!(facts[0].text.len() > 400);

    let formatted = svc.format_recalled_context(&facts, 60);
    assert!(
        formatted.contains("User loves Rust."),
        "format_recalled_context broke on oversized facts[0] and dropped smaller facts[1]: formatted={formatted:?}"
    );
}

#[test]
fn repro_iss015_lexical_embedder_handles_unicode_case_and_single_char_tokens() {
    let emb = DeterministicLexicalEmbedder::default();

    let upper = emb.embed_one("MÜNCHEN");
    let lower = emb.embed_one("münchen");
    let sim = cosine(&upper, &lower);
    assert!(
        sim > 0.99,
        "Unicode case mismatch for MÜNCHEN vs münchen: cosine={sim}"
    );

    let c_vec = emb.embed_one("C");
    let c_norm: f32 = c_vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!(
        c_norm > 0.5,
        "1-char token 'C' produced zero-norm vector (norm={c_norm})"
    );
}

#[tokio::test]
async fn accept_iss015_vector_store_concurrent_upsert_delete_scope_update_and_missing_error() {
    let db = Database::open_in_memory().await.expect("open db");
    SqliteFactStore::new(db.pool().clone())
        .migrate()
        .await
        .expect("migrate facts");
    let emb = DeterministicLexicalEmbedder::default();
    let store = Arc::new(
        ScopedSqliteVectorStore::open(db.pool().clone(), 256)
            .await
            .expect("open vector store"),
    );

    // 1. Missing fact & missing metadata["scope_key"] must return Err (no "default:" fallback).
    let missing_id = FactId::new_v4();
    let missing_vec = emb.embed_one("orphan vector");
    let err = store
        .upsert(missing_id, missing_vec.clone(), serde_json::json!({}))
        .await
        .expect_err("missing scope must error instead of falling back to default:");
    assert!(
        err.to_string().contains("cannot resolve scope"),
        "unexpected error: {err}"
    );

    // 2. Updating a fact_id to a new scope_key updates org_id/user_id in SQLite and moves partition.
    let moving_id = FactId::new_v4();
    let vec_a = emb.embed_one("moving partition vector");
    store
        .upsert(
            moving_id,
            vec_a.clone(),
            serde_json::json!({ "scope_key": "org_one:user_a" }),
        )
        .await
        .expect("upsert org_one");
    store
        .upsert(
            moving_id,
            vec_a.clone(),
            serde_json::json!({ "scope_key": "org_two:user_b" }),
        )
        .await
        .expect("move to org_two");

    let row =
        sqlx::query("SELECT org_id, user_id, scope_key FROM engram_vectors WHERE fact_id = ?1")
            .bind(moving_id.to_string())
            .fetch_one(db.pool())
            .await
            .expect("fetch row");
    assert_eq!(row.try_get::<String, _>("org_id").unwrap(), "org_two");
    assert_eq!(
        row.try_get::<Option<String>, _>("user_id")
            .unwrap()
            .as_deref(),
        Some("user_b")
    );
    assert_eq!(
        row.try_get::<String, _>("scope_key").unwrap(),
        "org_two:user_b"
    );

    let old_hits = store
        .search(
            &vec_a,
            &VectorFilter {
                scope: Some(Scope::user("org_one", "user_a")),
                min_score: None,
            },
            5,
        )
        .await
        .expect("search old partition");
    assert!(
        old_hits.is_empty(),
        "stale partition entry remained after move"
    );

    let new_hits = store
        .search(
            &vec_a,
            &VectorFilter {
                scope: Some(Scope::user("org_two", "user_b")),
                min_score: None,
            },
            5,
        )
        .await
        .expect("search new partition");
    assert_eq!(new_hits.len(), 1);

    // 3. Concurrent upsert/delete serialization keeps SQLite and in-memory partitions consistent.
    let mut handles = Vec::new();
    let mut race_ids = Vec::new();
    for i in 0..24 {
        let fid = FactId::new_v4();
        race_ids.push(fid);
        let st = Arc::clone(&store);
        let v = emb.embed_one(&format!("concurrent vector token {i}"));
        handles.push(tokio::spawn(async move {
            st.upsert(fid, v, serde_json::json!({ "scope_key": "companion:race" }))
                .await
                .expect("concurrent upsert");
            if i % 2 == 0 {
                st.delete(fid).await.expect("concurrent delete");
            }
        }));
    }
    for h in handles {
        h.await.expect("join");
    }

    let db_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM engram_vectors WHERE scope_key = 'companion:race'",
    )
    .fetch_one(db.pool())
    .await
    .expect("count");
    let mem_hits = store
        .search(
            &emb.embed_one("concurrent vector token"),
            &VectorFilter {
                scope: Some(Scope::user("companion", "race")),
                min_score: None,
            },
            100,
        )
        .await
        .expect("search race");
    assert_eq!(db_count, 12);
    assert_eq!(mem_hits.len(), 12);
}
