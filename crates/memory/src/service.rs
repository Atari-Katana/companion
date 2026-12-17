//! High-level persona-scoped `EngramMemoryService` implementing the 7-stage memory lifecycle.
//!
//! 1. Responsibility: Manages Engram initialization, scoped recall, storage, extraction, and consolidation.
//! 2. Why it exists: Enforces zero cross-persona memory leakage and clean lifecycle orchestration.
//! 3. Architectural boundaries: Service layer wrapping `engram::Memory`.
//! 4. Dependencies: `jamjet-engram`, `companion-{core,engine,storage}`, `tracing`.
//! 5. Relationships: Owned by `crates/app` and `crates/persona`, inspected by `crates/ui`.

use std::collections::HashSet;
use std::sync::Arc;

use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{DomainEvent, EventBus, PersonaId};
use companion_engine::DreadnoughtClient;
use companion_storage::Database;
use engram::{
    CharTokenEstimator, ConsolidationConfig, ConsolidationOp, ConsolidationResult,
    EmbeddingProvider, ExtractionConfig, Fact, FactFilter, FactId, LlmClient, Memory, MemoryTier,
    Message, Scope, SqliteFactStore, SqliteGraphStore, TokenEstimator, memory::RecallQuery,
};

use crate::embedder::{DeterministicLexicalEmbedder, HybridEmbedder};
use crate::error::MemoryServiceError;
use crate::llm_adapter::DreadnoughtLlmAdapter;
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
    memory: Arc<Memory>,
    embedder: Arc<dyn EmbeddingProvider>,
    vector_store: Arc<ScopedSqliteVectorStore>,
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

    async fn is_scope_empty(&self, scope: &Scope) -> Result<bool, MemoryServiceError> {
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
        let (t0, cap) = (std::time::Instant::now(), max_results.max(1));
        let mem_cfg = current_tuning().memory.clone();
        let (p_scope, lib_scope) = (persona_scope(persona_id), library_scope());
        let (p_empty_res, lib_empty_res) = tokio::join!(
            self.is_scope_empty(&p_scope),
            self.is_scope_empty(&lib_scope)
        );
        let (p_empty, lib_empty) = (p_empty_res?, lib_empty_res?);
        if p_empty && lib_empty {
            global_telemetry().record_recall(t0.elapsed().as_secs_f64() * 1000.0, false, 0);
            return Ok(Vec::new());
        }
        let make_q = |scope: &Scope, min_score: f64| RecallQuery {
            query: query.to_owned(),
            scope: Some(scope.clone()),
            max_results: cap,
            as_of: None,
            min_score: Some(min_score as f32),
        };
        let mem = &self.memory;
        let run_q = |q: Option<RecallQuery>| async move {
            match q {
                Some(q) => mem.recall(&q).await,
                None => Ok(Vec::new()),
            }
        };
        let (p_facts_res, lib_facts_res) = tokio::join!(
            run_q((!p_empty).then(|| make_q(&p_scope, mem_cfg.recall_min_score))),
            run_q((!lib_empty).then(|| make_q(&lib_scope, mem_cfg.library_recall_min_score))),
        );
        let (p_facts, lib_facts) = (p_facts_res?, lib_facts_res?);
        let single_scope_hit = p_facts.is_empty() || lib_facts.is_empty();

        let (mut seen, mut merged) = (HashSet::new(), Vec::new());
        for f in p_facts.into_iter().chain(lib_facts) {
            if (p_scope.contains(&f.scope) || lib_scope.contains(&f.scope)) && seen.insert(f.id) {
                merged.push(f);
            }
        }
        if merged.is_empty() {
            return Ok(Vec::new());
        }
        let out = if single_scope_hit {
            merged.truncate(cap);
            merged
        } else {
            let q_vec = self.embed_single(query).await?;
            let q_norm = crate::bge_math::dot_f32(&q_vec, &q_vec).sqrt();
            let inv_q_norm = if q_norm > 0.0 { 1.0 / q_norm } else { 0.0 };

            let mut scored: Vec<(f32, Fact)> = Vec::with_capacity(merged.len());
            for f in merged {
                let score = if f.embedding.len() == q_vec.len() {
                    cosine_with_q(&q_vec, inv_q_norm, &f.embedding)
                } else if let Some(s) = self
                    .vector_store
                    .cosine_with_stored(&f.scope, f.id, &q_vec, q_norm)
                {
                    s
                } else {
                    let fallback = self.embed_single(&f.text).await?;
                    cosine_with_q(&q_vec, inv_q_norm, &fallback)
                };
                scored.push((score, f));
            }
            scored.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.1.created_at.cmp(&a.1.created_at))
                    .then_with(|| a.1.id.cmp(&b.1.id))
            });
            scored.truncate(cap);
            scored.into_iter().map(|(_, f)| f).collect()
        };
        global_telemetry().record_recall(t0.elapsed().as_secs_f64() * 1000.0, true, out.len());
        Ok(out)
    }

    /// Recalls relevant chunks strictly within the shared `~/library` scope.
    pub async fn recall_library(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        let lib_scope = library_scope();
        let mut facts = self
            .memory
            .recall(&RecallQuery {
                query: query.to_owned(),
                scope: Some(lib_scope.clone()),
                max_results: max_results.max(1),
                as_of: None,
                min_score: Some(0.05),
            })
            .await?;
        facts.retain(|f| lib_scope.contains(&f.scope));
        Ok(facts)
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
        self.store_scoped_fact(persona_scope(persona_id), text, tier, category, source)
            .await
    }

    /// Stores a `~/library` document chunk in the shared global library Engram scope.
    pub async fn store_library_chunk(
        &self,
        text: &str,
        provenance: &str,
    ) -> Result<FactId, MemoryServiceError> {
        self.store_scoped_fact(
            library_scope(),
            text,
            MemoryTier::Knowledge,
            Some("library"),
            Some(provenance),
        )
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
        let mut removed = 0_u64;
        for &id in ids {
            self.memory.fact_store().invalidate_fact(id).await?;
            self.memory.vector_store().delete(id).await?;
            removed += 1;
        }
        Ok(removed)
    }

    async fn embed_single(&self, text: &str) -> Result<Vec<f32>, MemoryServiceError> {
        self.embedder
            .embed(&[text])
            .await?
            .pop()
            .ok_or_else(|| engram::MemoryError::Embedding("empty embedding".to_owned()).into())
    }

    async fn store_scoped_fact(
        &self,
        scope: Scope,
        text: &str,
        tier: MemoryTier,
        category: Option<&str>,
        source: Option<&str>,
    ) -> Result<FactId, MemoryServiceError> {
        let embedding = self.embed_single(text).await?;

        let mut fact = Fact::new(text, scope.clone());
        fact.tier = tier;
        fact.category = category.map(str::to_owned);
        fact.source = source.map(str::to_owned);
        fact.embedding = embedding.clone();

        let id = self.memory.fact_store().insert_fact(fact).await?;
        let meta = serde_json::json!({ "fact_id": id.to_string(), "scope_key": scope_partition_key(&scope) });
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
        let scope = persona_scope(persona_id);
        let mem_cfg = current_tuning().memory.clone();
        let mut cfg = ConsolidationConfig {
            summarize_threshold: mem_cfg.consolidation_summarize_threshold as usize,
            reflect_min_facts: mem_cfg.consolidation_reflect_min_facts as usize,
            ..ConsolidationConfig::default()
        };

        let conv_facts = self
            .list_scoped_facts_all(scope.clone(), Some(MemoryTier::Conversation))
            .await?;
        let unsummarized = conv_facts
            .iter()
            .filter(|f| {
                f.metadata
                    .get("summarized")
                    .and_then(serde_json::Value::as_bool)
                    != Some(true)
            })
            .count();
        if unsummarized < cfg.summarize_threshold {
            cfg.enabled_ops
                .retain(|op| *op != ConsolidationOp::Summarize);
        }

        let knowledge_facts = self
            .list_scoped_facts_all(scope.clone(), Some(MemoryTier::Knowledge))
            .await?;
        let latest_reflect_at = knowledge_facts
            .iter()
            .filter(|f| f.source.as_deref() == Some("consolidation:reflect"))
            .map(|f| f.created_at)
            .max();
        let new_knowledge = knowledge_facts
            .iter()
            .filter(|f| {
                f.source.as_deref() != Some("consolidation:reflect")
                    && latest_reflect_at.is_none_or(|ts| f.created_at > ts)
            })
            .count();
        if new_knowledge < cfg.reflect_min_facts {
            cfg.enabled_ops.retain(|op| *op != ConsolidationOp::Reflect);
        }

        let res = self.memory.consolidate(&scope, llm, cfg).await?;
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

    async fn list_scoped_facts_all(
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

fn cosine_with_q(q: &[f32], inv_q_norm: f32, b: &[f32]) -> f32 {
    let b_norm = crate::bge_math::dot_f32(b, b).sqrt();
    if inv_q_norm == 0.0 || b_norm == 0.0 || q.len() != b.len() {
        0.0
    } else {
        crate::bge_math::dot_f32(q, b) * inv_q_norm / b_norm
    }
}
