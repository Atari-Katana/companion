//! High-level persona-scoped `EngramMemoryService` implementing the 7-stage memory lifecycle.
//!
//! 1. Responsibility: Manages Engram initialization, scoped recall, storage, extraction, and consolidation.
//! 2. Why it exists: Enforces zero cross-persona memory leakage and clean lifecycle orchestration.
//! 3. Architectural boundaries: Service layer wrapping `engram::Memory`.
//! 4. Dependencies: `jamjet-engram`, `dreadnought-{core,engine,storage}`, `tracing`.
//! 5. Relationships: Owned by `crates/app` and `crates/persona`, inspected by `crates/ui`.

use std::sync::Arc;

use dreadnought_core::{DomainEvent, EventBus, PersonaId};
use dreadnought_engine::DreadnoughtClient;
use dreadnought_storage::Database;
use engram::{
    CharTokenEstimator, ConsolidationConfig, ConsolidationResult, EmbeddingProvider,
    ExtractionConfig, Fact, FactFilter, FactId, LlmClient, Memory, MemoryTier, Message, Scope,
    SqliteFactStore, SqliteGraphStore, TokenEstimator, memory::RecallQuery,
};

use crate::embedder::DeterministicLexicalEmbedder;
use crate::error::MemoryServiceError;
use crate::llm_adapter::DreadnoughtLlmAdapter;
use crate::vector_store::{ScopedSqliteVectorStore, scope_partition_key};

const ORG_ID: &str = "dreadnought";

/// Returns the strict Engram [`Scope`] for `persona_id`.
#[must_use]
pub fn persona_scope(persona_id: PersonaId) -> Scope {
    Scope::user(ORG_ID, persona_id.to_string())
}

/// Returns the canonical partition key for `persona_id`.
#[must_use]
pub fn scope_key(persona_id: PersonaId) -> String {
    scope_partition_key(&persona_scope(persona_id))
}

/// Embedded `jamjet-engram` memory service strictly isolated per [`PersonaId`].
#[derive(Clone)]
pub struct EngramMemoryService {
    memory: Arc<Memory>,
    embedder: Arc<DeterministicLexicalEmbedder>,
    event_bus: EventBus,
}

impl EngramMemoryService {
    /// Initializes Engram stores on top of the shared SQLite WAL `Database`.
    pub async fn open(db: &Database, event_bus: EventBus) -> Result<Self, MemoryServiceError> {
        let pool = db.pool().clone();
        let fact_store = SqliteFactStore::new(pool.clone());
        fact_store
            .migrate()
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        let graph_store = SqliteGraphStore::new(pool.clone());
        graph_store
            .migrate()
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        let embedder = Arc::new(DeterministicLexicalEmbedder::default());
        let vector_store = ScopedSqliteVectorStore::open(pool, embedder.dimensions()).await?;

        let memory = Memory::new(
            Arc::new(fact_store),
            Arc::new(vector_store),
            Arc::new(graph_store),
            embedder.clone(),
        );

        Ok(Self {
            memory: Arc::new(memory),
            embedder,
            event_bus,
        })
    }

    /// Stage 1: Recalls relevant valid facts strictly within `persona_id`'s scope.
    pub async fn recall_for_turn(
        &self,
        persona_id: PersonaId,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        let scope = persona_scope(persona_id);
        let q = RecallQuery {
            query: query.to_owned(),
            scope: Some(scope.clone()),
            max_results: max_results.max(1),
            as_of: None,
            min_score: Some(0.05),
        };
        let mut facts = self.memory.recall(&q).await?;
        facts.retain(|f| scope.contains(&f.scope));
        Ok(facts)
    }

    /// Stages 2 & 3: Formats recalled facts under a hard `token_budget` with provenance metadata.
    #[must_use]
    pub fn format_recalled_context(&self, facts: &[Fact], token_budget: usize) -> String {
        if facts.is_empty() || token_budget == 0 {
            return String::new();
        }
        let est = CharTokenEstimator;
        let mut lines = Vec::new();
        let mut used = 8_usize;
        for f in facts {
            let tier = match f.tier {
                MemoryTier::Working => "working",
                MemoryTier::Conversation => "conversation",
                MemoryTier::Knowledge => "knowledge",
            };
            let src = f.source.as_deref().unwrap_or("memory");
            let line = format!("- [{tier} | {src}] {}", f.text);
            let cost = est.estimate(&line) + 1;
            if used + cost > token_budget {
                break;
            }
            used += cost;
            lines.push(line);
        }
        if lines.is_empty() {
            String::new()
        } else {
            format!("[RECALLED PERSONA MEMORY]\n{}", lines.join("\n"))
        }
    }

    /// Stage 6 (direct store): Stores a fact with explicit tier, category, and provenance inside `persona_id`.
    pub async fn store_fact(
        &self,
        persona_id: PersonaId,
        text: &str,
        tier: MemoryTier,
        category: Option<&str>,
        source: Option<&str>,
    ) -> Result<FactId, MemoryServiceError> {
        let scope = persona_scope(persona_id);
        let mut embeddings = self.embedder.embed(&[text]).await?;
        let embedding = embeddings
            .pop()
            .ok_or_else(|| engram::MemoryError::Embedding("empty embedding".to_owned()))?;

        let mut fact = Fact::new(text, scope.clone());
        fact.tier = tier;
        fact.category = category.map(str::to_owned);
        fact.source = source.map(str::to_owned);
        fact.embedding = embedding.clone();

        let id = self.memory.fact_store().insert_fact(fact).await?;
        let meta = serde_json::json!({
            "fact_id": id.to_string(),
            "scope_key": scope_partition_key(&scope),
        });
        self.memory
            .vector_store()
            .upsert(id, embedding, meta)
            .await?;
        Ok(id)
    }

    /// Stage 5 & 6: Extracts durable facts/entities/relationships via Dreadnought transport.
    pub async fn extract_turn_facts(
        &self,
        persona_id: PersonaId,
        user_text: &str,
        assistant_text: &str,
        client: &DreadnoughtClient,
        model_id: Option<String>,
    ) -> Result<Vec<FactId>, MemoryServiceError> {
        let llm: Box<dyn LlmClient> =
            Box::new(DreadnoughtLlmAdapter::new(client.clone(), model_id));
        let messages = [Message::user(user_text), Message::assistant(assistant_text)];
        let ids = self
            .memory
            .add_messages(
                &messages,
                persona_scope(persona_id),
                llm,
                ExtractionConfig::default(),
            )
            .await?;
        Ok(ids)
    }

    /// Stage 7: Runs consolidation (decay, promote, dedup, optional summarize/reflect) for `persona_id`.
    pub async fn consolidate_persona(
        &self,
        persona_id: PersonaId,
        llm: Option<&dyn LlmClient>,
    ) -> Result<ConsolidationResult, MemoryServiceError> {
        let cfg = ConsolidationConfig {
            summarize_threshold: 25,
            ..ConsolidationConfig::default()
        };
        let res = self
            .memory
            .consolidate(&persona_scope(persona_id), llm, cfg)
            .await?;
        let merged = res.facts_deduped + res.facts_summarized + res.facts_promoted;
        self.event_bus.publish(DomainEvent::MemoryConsolidated {
            persona_id,
            merged_count: merged,
            status: "completed".to_owned(),
        });
        Ok(res)
    }

    /// Lists currently valid facts strictly inside `persona_id`'s scope.
    pub async fn list_persona_facts(
        &self,
        persona_id: PersonaId,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        let filter = FactFilter::new().with_scope(persona_scope(persona_id));
        Ok(self.memory.fact_store().list_facts(&filter).await?)
    }

    /// Hard-deletes all facts, vectors, and graph entries belonging solely to `persona_id`.
    pub async fn delete_persona_memory(
        &self,
        persona_id: PersonaId,
    ) -> Result<u64, MemoryServiceError> {
        Ok(self
            .memory
            .delete_user_data(persona_scope(persona_id))
            .await?)
    }
}
