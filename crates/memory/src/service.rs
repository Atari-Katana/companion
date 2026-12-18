//! High-level persona-scoped `EngramMemoryService` implementing the 7-stage memory lifecycle.
//!
//! 1. Responsibility: Manages Engram initialization, scoped recall, storage, extraction, and consolidation.
//! 2. Why it exists: Enforces zero cross-persona memory leakage and clean lifecycle orchestration.
//! 3. Architectural boundaries: Service layer wrapping `engram::Memory`.
//! 4. Dependencies: `jamjet-engram`, `companion-{core,engine,storage}`, `tracing`.
//! 5. Relationships: Owned by `crates/app` and `crates/persona`, inspected by `crates/ui`.

use std::sync::Arc;

use chrono::Utc;
use companion_core::{DomainEvent, EventBus, PersonaId};
use companion_engine::DreadnoughtClient;
use companion_storage::{Database, MemoryIntegrityRepository};
use engram::{
    CharTokenEstimator, ConsolidationResult, EmbeddingProvider, Fact, FactFilter, FactId,
    LlmClient, Memory, MemoryTier, Scope, SqliteFactStore, SqliteGraphStore, TokenEstimator,
};

use crate::embedder::{DeterministicLexicalEmbedder, HybridEmbedder};
use crate::epistemic::ExtractionTurnContext;
use crate::error::MemoryServiceError;
use crate::vector_store::{ScopedSqliteVectorStore, scope_partition_key};

const ORG_ID: &str = "companion";
const LIBRARY_USER_ID: &str = "library";
const FACT_PAGE_LIMIT: u32 = 200;

/// Returns the strict Engram [`Scope`] for `persona_id`.
#[must_use]
pub fn persona_scope(persona_id: PersonaId) -> Scope {
    Scope::user(ORG_ID, persona_id.to_string())
}

/// Returns the shared Engram [`Scope`] for ingested `~/library` chunks.
#[must_use]
pub fn library_scope() -> Scope {
    Scope::user(ORG_ID, LIBRARY_USER_ID)
}

/// Returns the canonical partition key for `persona_id`.
#[must_use]
pub fn scope_key(persona_id: PersonaId) -> String {
    scope_partition_key(&persona_scope(persona_id))
}

/// Embedded `jamjet-engram` memory service strictly isolated per [`PersonaId`].
#[derive(Clone)]
pub struct EngramMemoryService {
    pub(crate) memory: Arc<Memory>,
    pub(crate) embedder: Arc<dyn EmbeddingProvider>,
    pub(crate) vector_store: Arc<ScopedSqliteVectorStore>,
    pub(crate) db: Database,
    pub(crate) mgi_repo: MemoryIntegrityRepository,
    embedder_backend_name: &'static str,
    event_bus: EventBus,
}

impl EngramMemoryService {
    /// Initializes Engram stores on top of the shared SQLite WAL `Database` using the lexical embedder.
    pub async fn open(db: &Database, event_bus: EventBus) -> Result<Self, MemoryServiceError> {
        let embedder: Arc<dyn EmbeddingProvider> =
            Arc::new(DeterministicLexicalEmbedder::default());
        Self::open_with_embedder(db, event_bus, embedder, "lexical").await
    }

    /// Initializes Engram stores using an explicit [`EmbeddingProvider`] and backend label.
    pub async fn open_with_embedder(
        db: &Database,
        event_bus: EventBus,
        embedder: Arc<dyn EmbeddingProvider>,
        backend_name: &'static str,
    ) -> Result<Self, MemoryServiceError> {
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

        let vector_store =
            Arc::new(ScopedSqliteVectorStore::open(pool, embedder.dimensions()).await?);
        if let Err(err) = vector_store.sync_historical_flags_from_facts().await {
            tracing::warn!(%err, "Engram historical vector flag sync skipped");
        }
        let mgi_repo = MemoryIntegrityRepository::new(db.clone());
        if let Err(err) = mgi_repo.backfill_legacy_facts_from_engram().await {
            tracing::warn!(%err, "MGI legacy provenance backfill skipped");
        }
        if let Err(err) = vector_store
            .reconcile_missing_vectors(&fact_store, embedder.as_ref())
            .await
        {
            tracing::warn!(%err, "Engram missing-vector reconciliation skipped");
        }

        let memory = Memory::new(
            Arc::new(fact_store),
            vector_store.clone(),
            Arc::new(graph_store),
            embedder.clone(),
        );

        Ok(Self {
            memory: Arc::new(memory),
            embedder,
            vector_store,
            db: db.clone(),
            mgi_repo,
            embedder_backend_name: backend_name,
            event_bus,
        })
    }

    /// Initializes Engram stores with [`HybridEmbedder::auto_detect`] (`http -> bge -> lexical`).
    pub async fn open_production(
        db: &Database,
        event_bus: EventBus,
        http_url: Option<String>,
    ) -> Result<Self, MemoryServiceError> {
        let hybrid = HybridEmbedder::auto_detect(http_url);
        let backend_name = hybrid.backend_name();
        let embedder: Arc<dyn EmbeddingProvider> = Arc::new(hybrid);
        Self::open_with_embedder(db, event_bus, embedder, backend_name).await
    }

    /// Returns the active embedding backend name (e.g. `"http"`, `"bge-small-en-v1.5"`, or `"lexical"`).
    #[must_use]
    pub const fn embedder_backend(&self) -> &'static str {
        self.embedder_backend_name
    }

    pub(crate) async fn is_scope_empty(&self, scope: &Scope) -> Result<bool, MemoryServiceError> {
        if self.vector_store.scope_count(scope) > 0 {
            return Ok(false);
        }
        let mut filter = FactFilter::new().with_scope(scope.clone());
        filter.limit = 1;
        filter.offset = 0;
        let facts = self.memory.fact_store().list_facts(&filter).await?;
        Ok(facts.is_empty())
    }

    /// Stage 1: Recalls relevant valid facts within `persona_id`'s scope plus shared `~/library` chunks.
    pub async fn recall_for_turn(
        &self,
        persona_id: PersonaId,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        let bundle = self
            .recall_evidence_for_turn(persona_id, query, max_results, false)
            .await?;
        Ok(bundle.current.into_iter().map(|ev| ev.fact).collect())
    }

    /// Recalls relevant chunks strictly within the shared `~/library` scope.
    pub async fn recall_library(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        let lib_scope = library_scope();
        if self.is_scope_empty(&lib_scope).await? {
            return Ok(Vec::new());
        }
        let cap = max_results.max(1);
        let q_vec = self.embed_single(query).await?;
        let mut by_id: std::collections::HashMap<FactId, f32> = std::collections::HashMap::new();
        let vec_hits = engram::VectorStore::search(
            self.vector_store.as_ref(),
            &q_vec,
            &engram::VectorFilter {
                scope: Some(lib_scope.clone()),
                min_score: Some(0.05),
            },
            cap * 3,
        )
        .await?;
        for m in vec_hits {
            by_id.insert(m.id, m.score);
        }
        if let Ok(fts) = crate::temporal_queries::fts_search_scoped(
            self.db.pool(),
            query,
            &lib_scope,
            false,
            cap * 3,
        )
        .await
        {
            for (f, _) in fts {
                by_id.entry(f.id).or_insert(0.45);
            }
        }
        let mut scored = Vec::with_capacity(by_id.len());
        let mut all_lib = self
            .list_scoped_facts_all(lib_scope.clone(), Some(MemoryTier::Knowledge))
            .await?;
        all_lib.retain(|f| lib_scope.contains(&f.scope) && f.is_valid());
        for f in all_lib {
            if let Some(&s) = by_id.get(&f.id) {
                scored.push((s, f));
            }
        }
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        Ok(scored.into_iter().take(cap).map(|(_, f)| f).collect())
    }

    /// Stages 2 & 3: Formats recalled facts under a hard `token_budget` with provenance metadata.
    #[must_use]
    pub fn format_recalled_context(&self, facts: &[Fact], token_budget: usize) -> String {
        if facts.is_empty() || token_budget <= 8 {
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
                continue;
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
        self.store_default_fact(persona_id, text, tier, category, source)
            .await
    }

    /// Stores a `~/library` document chunk in the shared global library Engram scope.
    pub async fn store_library_chunk(
        &self,
        text: &str,
        provenance: &str,
    ) -> Result<FactId, MemoryServiceError> {
        let rel = provenance
            .strip_prefix("library:")
            .and_then(|s| s.rsplit_once("#chunk:").map(|(r, _)| r))
            .unwrap_or(provenance);
        self.store_library_chunk_with_provenance(text, provenance, rel)
            .await
    }

    /// Lists all valid `FactId`s belonging to `library:{rel_path}#chunk:*` in the shared library scope.
    pub async fn list_library_chunk_ids(
        &self,
        rel_path: &str,
    ) -> Result<Vec<FactId>, MemoryServiceError> {
        let prefix = format!("library:{rel_path}#chunk:");
        let facts = self
            .list_scoped_facts_all(library_scope(), Some(MemoryTier::Knowledge))
            .await?;
        Ok(facts
            .into_iter()
            .filter(|f| f.source.as_deref().is_some_and(|s| s.starts_with(&prefix)))
            .map(|f| f.id)
            .collect())
    }

    /// Invalidates facts and removes vector index entries for the supplied `FactId`s.
    pub async fn rollback_fact_ids(&self, ids: &[FactId]) -> Result<u64, MemoryServiceError> {
        self.rollback_fact_ids_mgi(ids).await
    }

    pub(crate) async fn embed_single(&self, text: &str) -> Result<Vec<f32>, MemoryServiceError> {
        self.embedder
            .embed(&[text])
            .await?
            .pop()
            .ok_or_else(|| engram::MemoryError::Embedding("empty embedding".to_owned()).into())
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
        let ctx = ExtractionTurnContext {
            conversation_id: None,
            user_message_id: None,
            assistant_message_id: None,
            persona_id,
            user_timestamp: Utc::now(),
            persistence_category: None,
            model_id,
        };
        self.extract_turn_facts_with_context(user_text, assistant_text, client, ctx)
            .await
    }

    /// Stage 7: Runs Companion-owned evidence-preserving consolidation for `persona_id`.
    pub async fn consolidate_persona(
        &self,
        persona_id: PersonaId,
        llm: Option<&dyn LlmClient>,
    ) -> Result<ConsolidationResult, MemoryServiceError> {
        let res = crate::consolidation::consolidate_persona_mgi(self, persona_id, llm).await?;
        let merged = res.facts_deduped + res.facts_summarized + res.facts_promoted;
        self.event_bus.publish(DomainEvent::MemoryConsolidated {
            persona_id,
            merged_count: merged,
            status: "completed".to_owned(),
        });
        Ok(res)
    }

    /// Lists all currently valid facts strictly inside `persona_id`'s scope (paginated).
    pub async fn list_persona_facts(
        &self,
        persona_id: PersonaId,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        self.list_scoped_facts_all(persona_scope(persona_id), None)
            .await
    }

    pub(crate) async fn list_scoped_facts_all(
        &self,
        scope: Scope,
        tier: Option<MemoryTier>,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        let (mut out, mut offset) = (Vec::new(), 0_u32);
        loop {
            let mut filter = FactFilter::new().with_scope(scope.clone());
            (filter.tier, filter.limit, filter.offset) = (tier.clone(), FACT_PAGE_LIMIT, offset);
            let page = self.memory.fact_store().list_facts(&filter).await?;
            let done = page.len() < FACT_PAGE_LIMIT as usize;
            out.extend(page);
            if done {
                return Ok(out);
            }
            offset = offset.saturating_add(FACT_PAGE_LIMIT);
        }
    }

    /// Hard-deletes all facts, vectors, MGI provenance, and graph entries belonging solely to `persona_id`.
    pub async fn delete_persona_memory(
        &self,
        persona_id: PersonaId,
    ) -> Result<u64, MemoryServiceError> {
        self.delete_persona_memory_mgi(persona_id).await
    }
}
