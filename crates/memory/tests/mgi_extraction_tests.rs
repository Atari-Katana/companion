//! Regression tests for scoped post-turn extraction cancellation (INT-001).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use companion_core::{ConversationId, EngineConfig, EventBus, MessageId, PersonaId};
use companion_engine::DreadnoughtClient;
use companion_memory::embedder::DeterministicLexicalEmbedder;
use companion_memory::{EngramMemoryService, ExtractionTurnContext};
use companion_storage::Database;
use engram::{EmbeddingProvider, MemoryError};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;

struct CancellingAfterLlmEmbedder {
    inner: DeterministicLexicalEmbedder,
    cancel: CancellationToken,
}

#[async_trait]
impl EmbeddingProvider for CancellingAfterLlmEmbedder {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        self.cancel.cancel();
        self.inner.embed(texts).await
    }

    fn dimensions(&self) -> usize {
        self.inner.dimensions()
    }
}

fn spawn_counting_mock(reply: String) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock listener");
    let addr = listener.local_addr().expect("local addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0_u8; 8192];
            let _ = stream.read(&mut buf);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let body = serde_json::json!({
                "id": "chatcmpl-extract-cancel",
                "model": "mock-model",
                "choices": [{
                    "message": { "role": "assistant", "content": reply },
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
    (format!("http://{addr}"), hits)
}

fn turn_ctx(persona_id: PersonaId) -> ExtractionTurnContext {
    ExtractionTurnContext {
        conversation_id: Some(ConversationId::new()),
        user_message_id: Some(MessageId::new()),
        assistant_message_id: Some(MessageId::new()),
        persona_id,
        user_timestamp: Utc::now(),
        persistence_category: Some("LongTermSemantic".to_owned()),
        model_id: None,
    }
}

#[tokio::test]
async fn precancelled_token_skips_llm_call_and_inserts_nothing() {
    let dir = tempdir().unwrap();
    let db = Database::open(&dir.path().join("precancel.db"), 5_000)
        .await
        .unwrap();
    let mem = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let (url, hits) = spawn_counting_mock("{\"facts\":[]}".to_owned());
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        ..Default::default()
    })
    .unwrap();

    let token = CancellationToken::new();
    token.cancel();

    let pid = PersonaId::new();
    let (ids, cancelled) = mem
        .extract_turn_facts_with_context_cancellable(
            "My favorite locomotive is The Valiant.",
            "Noted.",
            &client,
            turn_ctx(pid),
            &token,
        )
        .await
        .unwrap();

    assert!(cancelled, "pre-cancelled token should report cancelled");
    assert!(ids.is_empty());
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "pre-cancelled extraction must not call Dreadnought"
    );
    assert!(mem.list_persona_facts(pid).await.unwrap().is_empty());
}

#[tokio::test]
async fn cancel_after_llm_response_still_commits_extracted_fact() {
    let dir = tempdir().unwrap();
    let db = Database::open(&dir.path().join("post_llm_cancel.db"), 5_000)
        .await
        .unwrap();
    let token = CancellationToken::new();
    let embedder: Arc<dyn EmbeddingProvider> = Arc::new(CancellingAfterLlmEmbedder {
        inner: DeterministicLexicalEmbedder::default(),
        cancel: token.clone(),
    });
    let mem =
        EngramMemoryService::open_with_embedder(&db, EventBus::default(), embedder, "cancelling")
            .await
            .unwrap();

    let reply = serde_json::json!({
        "facts": [{
            "text": "The user's HO-scale railway is the New Victoria Short Line Railway with The Valiant at Sommerfeld.",
            "category": "preference",
            "confidence": 0.98
        }]
    })
    .to_string();
    let (url, hits) = spawn_counting_mock(reply);
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        ..Default::default()
    })
    .unwrap();

    let pid = PersonaId::new();
    let (ids, cancelled) = mem
        .extract_turn_facts_with_context_cancellable(
            "Always remember my preference: my HO-scale railway is the New Victoria Short Line Railway set in 1895 Sierra Nevada foothills with The Valiant serving Sommerfeld.",
            "Recorded your railway.",
            &client,
            turn_ctx(pid),
            &token,
        )
        .await
        .unwrap();

    assert!(token.is_cancelled(), "embedder should have cancelled token");
    assert!(
        !cancelled,
        "once LLM responded, post-LLM local commit must complete"
    );
    assert_eq!(ids.len(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let facts = mem.list_persona_facts(pid).await.unwrap();
    assert_eq!(facts.len(), 1);
    assert!(facts[0].text.contains("New Victoria Short Line Railway"));
}

#[tokio::test]
async fn malformed_extractor_json_fails_closed_without_error() {
    let dir = tempdir().unwrap();
    let db = Database::open(&dir.path().join("malformed_ext.db"), 5_000)
        .await
        .unwrap();
    let mem = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let (url, hits) = spawn_counting_mock("NOT_JSON { broken: [".to_owned());
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url,
        ..Default::default()
    })
    .unwrap();

    let pid = PersonaId::new();
    let ids = mem
        .extract_turn_facts_with_context(
            "My workshop micrometer is 0.001 inch.",
            "Recorded.",
            &client,
            turn_ctx(pid),
        )
        .await
        .expect("malformed JSON must degrade gracefully without returning Err");

    assert!(ids.is_empty());
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(mem.list_persona_facts(pid).await.unwrap().is_empty());
}

#[tokio::test]
async fn assistant_injected_digit_and_multiclause_hypothetical_are_blocked() {
    use companion_core::EpistemicStatus;
    use companion_memory::epistemic::classify_clause_grounding;

    // C4 exploit 1: 1-digit number + adjective invented solely by assistant on imperative query.
    let res1 = classify_clause_grounding(
        "Tell me about Sommerfeld station platforms.",
        "Sommerfeld station has 9 granite platforms.",
        "Sommerfeld station has 9 granite platforms.",
        None,
        Some("explicit"),
        Some("user"),
        0.95,
    );
    assert!(
        !res1.accept,
        "assistant-hallucinated 1-digit count & modifier must be rejected: {res1:?}"
    );

    // C4 exploit 2: multi-clause quote must not strip leading hypothetical framing.
    let res2 = classify_clause_grounding(
        "Suppose this: The bridge was made of cast iron.",
        "Interesting hypothesis.",
        "The bridge was made of cast iron.",
        Some("The bridge was made of cast iron."),
        Some("explicit"),
        Some("user"),
        0.95,
    );
    if res2.accept {
        assert_eq!(res2.epistemic_status, EpistemicStatus::Hypothetical);
    }
}
