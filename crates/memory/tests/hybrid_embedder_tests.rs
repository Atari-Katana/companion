//! Integration tests for `HttpEmbeddingProvider`, `HybridEmbedder`, mixed-dimension
//! `ScopedSqliteVectorStore` hydration/search, and `EngramMemoryService` empty-store fast-path.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use companion_core::{EventBus, PersonaId};
use companion_memory::{
    DeterministicLexicalEmbedder, EngramMemoryService, HttpEmbeddingProvider, HybridEmbedder,
    ScopedSqliteVectorStore, persona_scope,
};
use companion_storage::Database;
use engram::{
    EmbeddingProvider, FactId, MemoryError, MemoryTier, SqliteFactStore, VectorFilter, VectorStore,
};
use sqlx::Row;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn read_http_request(stream: &mut TcpStream) -> (String, serde_json::Value) {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0_u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.expect("read request");
        assert!(n > 0, "unexpected EOF reading HTTP headers");
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let headers_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let content_length = headers_str
        .lines()
        .find_map(|line| {
            let (name, val) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                val.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);

    while buf.len() < header_end + content_length {
        let n = stream.read(&mut tmp).await.expect("read body");
        assert!(n > 0, "unexpected EOF reading HTTP body");
        buf.extend_from_slice(&tmp[..n]);
    }

    let body_bytes = &buf[header_end..header_end + content_length];
    let body_json: serde_json::Value =
        serde_json::from_slice(body_bytes).expect("parse request JSON");
    (headers_str, body_json)
}

async fn spawn_mock_embeddings_server(
    expected_requests: usize,
) -> (
    String,
    Arc<AtomicUsize>,
    Arc<tokio::sync::Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock listener");
    let addr = listener.local_addr().expect("local_addr");
    let base_url = format!("http://{addr}/v1/");
    let request_count = Arc::new(AtomicUsize::new(0));
    let seen_paths = Arc::new(tokio::sync::Mutex::new(Vec::new()));

    let count_clone = Arc::clone(&request_count);
    let paths_clone = Arc::clone(&seen_paths);

    let handle = tokio::spawn(async move {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let (headers, body) = read_http_request(&mut stream).await;
            count_clone.fetch_add(1, Ordering::SeqCst);

            let first_line = headers.lines().next().unwrap_or_default().to_owned();
            paths_clone.lock().await.push(first_line);

            let inputs = body["input"].as_array().expect("input array");
            let mut data = Vec::with_capacity(inputs.len());
            for (i, item) in inputs.iter().enumerate() {
                let text = item.as_str().unwrap_or_default();
                let mut vec = vec![0.0_f32; 384];
                vec[0] = (text.len() as f32 + 1.0) * 0.1;
                vec[1] = 1.0;
                data.push(serde_json::json!({
                    "object": "embedding",
                    "index": i,
                    "embedding": vec,
                }));
            }
            // Reverse order on multi-item batches to verify index sorting.
            data.reverse();

            let resp_json = serde_json::json!({
                "object": "list",
                "data": data,
                "model": "mock-embed",
            })
            .to_string();

            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_json.len(),
                resp_json
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            let _ = stream.shutdown().await;
        }
    });

    (base_url, request_count, seen_paths, handle)
}

#[tokio::test]
async fn http_embedder_and_hybrid_cache_hit_skips_duplicate_http_call() {
    // Only 2 HTTP calls should happen for 3 embed operations (first call misses, second hits cache, third batch misses).
    let (base_url, count, paths, handle) = spawn_mock_embeddings_server(2).await;

    let provider = HttpEmbeddingProvider::new(
        base_url,
        Some("test-model".to_owned()),
        Some("secret-key".to_owned()),
        384,
    )
    .expect("construct HttpEmbeddingProvider");
    let hybrid = HybridEmbedder::with_http(provider);
    assert_eq!(hybrid.backend_name(), "http");
    assert_eq!(hybrid.dimensions(), 384);

    let v1 = hybrid
        .embed_one("  hello world  ")
        .await
        .expect("first embed");
    assert_eq!(v1.len(), 384);
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // Normalized equivalent text must hit the 64-entry cache and avoid a second HTTP call.
    let v2 = hybrid.embed_one("hello world").await.expect("cached embed");
    assert_eq!(v1, v2);
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // Batch with 1 cached ("hello world") + 2 new misses -> sends only 2 texts in 1 HTTP call.
    let batch = hybrid
        .embed(&["hello world", "alpha", "beta text"])
        .await
        .expect("batch embed");
    assert_eq!(batch.len(), 3);
    assert_eq!(batch[0], v1);
    assert!((batch[1][0] - 0.6).abs() < 1e-5);
    assert!((batch[2][0] - 1.0).abs() < 1e-5);
    assert_eq!(count.load(Ordering::SeqCst), 2);

    handle.await.expect("mock server task");
    let recorded_paths = paths.lock().await;
    assert!(
        recorded_paths
            .iter()
            .all(|line| line.starts_with("POST /v1/embeddings ")),
        "expected normalized /v1/embeddings path, got: {:?}",
        *recorded_paths
    );
}

#[tokio::test]
async fn mixed_256_and_384_dim_vectors_survive_and_search_cleanly() {
    let db = Database::open_in_memory().await.expect("open db");
    SqliteFactStore::new(db.pool().clone())
        .migrate()
        .await
        .expect("migrate facts");

    let legacy_id = FactId::new_v4();
    let modern_id = FactId::new_v4();
    let scope = persona_scope(PersonaId::new());
    let sk = format!("{}:{}", scope.org_id, scope.user_id.as_deref().unwrap());

    // Populate a 256-dim legacy vector via ScopedSqliteVectorStore(256).
    let store_256 = ScopedSqliteVectorStore::open(db.pool().clone(), 256)
        .await
        .expect("open 256 store");
    let vec_256 = vec![0.25_f32; 256];
    store_256
        .upsert(legacy_id, vec_256, serde_json::json!({ "scope_key": sk }))
        .await
        .expect("upsert 256");

    // Reopen with 384-dim store and upsert a 384-dim vector alongside the legacy row.
    let store_384 = ScopedSqliteVectorStore::open(db.pool().clone(), 384)
        .await
        .expect("open 384 store");
    assert_eq!(store_384.total_count(), 0);
    assert_eq!(store_384.scope_count(&scope), 0);

    let mut vec_384 = vec![0.0_f32; 384];
    vec_384[0] = 1.0;
    store_384
        .upsert(
            modern_id,
            vec_384.clone(),
            serde_json::json!({ "scope_key": sk }),
        )
        .await
        .expect("upsert 384");
    assert_eq!(store_384.total_count(), 1);
    assert_eq!(store_384.scope_count(&scope), 1);

    // Confirm both 256-dim and 384-dim rows remain persisted in SQLite.
    let row = sqlx::query("SELECT COUNT(*) AS cnt FROM engram_vectors")
        .fetch_one(db.pool())
        .await
        .expect("count rows");
    let total_sql_rows: i64 = row.try_get("cnt").expect("cnt");
    assert_eq!(total_sql_rows, 2);

    // Search cleanly returns only the 384-dim match without dimension mismatch errors.
    let hits = store_384
        .search(
            &vec_384,
            &VectorFilter {
                scope: Some(scope),
                min_score: Some(0.5),
            },
            5,
        )
        .await
        .expect("search 384");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, modern_id);
}

#[derive(Clone)]
struct CountingEmbedder {
    inner: DeterministicLexicalEmbedder,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl EmbeddingProvider for CountingEmbedder {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.embed(texts).await
    }

    fn dimensions(&self) -> usize {
        self.inner.dimensions()
    }
}

#[tokio::test]
async fn empty_store_fast_path_skips_embedding_inference_on_recall() {
    let db = Database::open_in_memory().await.expect("open db");
    let calls = Arc::new(AtomicUsize::new(0));
    let counting = CountingEmbedder {
        inner: DeterministicLexicalEmbedder::default(),
        calls: Arc::clone(&calls),
    };

    let svc = EngramMemoryService::open_with_embedder(
        &db,
        EventBus::default(),
        Arc::new(counting),
        "counting-mock",
    )
    .await
    .expect("open service");
    assert_eq!(svc.embedder_backend(), "counting-mock");

    let pid = PersonaId::new();
    let empty_recall = svc
        .recall_for_turn(pid, "Rust async sqlite", 5)
        .await
        .expect("empty recall");
    assert!(empty_recall.is_empty());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "empty store must not invoke embedder during recall_for_turn"
    );

    // Store a fact, reset counter, and verify recall_for_turn invokes the embedder and returns the fact.
    svc.store_fact(
        pid,
        "User builds Rust async SQLite systems.",
        MemoryTier::Knowledge,
        Some("preference"),
        Some("test"),
    )
    .await
    .expect("store fact");
    calls.store(0, Ordering::SeqCst);

    let hits = svc
        .recall_for_turn(pid, "Rust async sqlite", 5)
        .await
        .expect("populated recall");
    assert_eq!(hits.len(), 1);
    assert!(
        calls.load(Ordering::SeqCst) >= 1,
        "non-empty store must invoke embedder during recall_for_turn"
    );
}

#[tokio::test]
async fn open_with_embedder_reconciles_legacy_256d_vectors_to_new_dims() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("legacy_reconcile.db");
    let pid = PersonaId::new();

    {
        let db = Database::open(&db_path, 5000).await.expect("open db 1");
        let svc256 = EngramMemoryService::open(&db, EventBus::default())
            .await
            .expect("open 256d service");
        svc256
            .store_fact(
                pid,
                "The user's name is David Jackson",
                MemoryTier::Conversation,
                None,
                None,
            )
            .await
            .expect("store legacy 256d fact");
        db.close().await;
    }

    let db2 = Database::open(&db_path, 5000).await.expect("open db 2");
    let emb384 = Arc::new(companion_memory::DeterministicLexicalEmbedder::new(384));
    let svc384 =
        EngramMemoryService::open_with_embedder(&db2, EventBus::default(), emb384, "lexical-384")
            .await
            .expect("reconcile to 384d");
    let recalled = svc384
        .recall_for_turn(pid, "What is the user's name David Jackson?", 5)
        .await
        .expect("recall after reconcile");
    assert!(
        recalled.iter().any(|f| f.text.contains("David Jackson")),
        "expected legacy 256d fact reconciled into 384d recall: {recalled:?}"
    );
    db2.close().await;
}
