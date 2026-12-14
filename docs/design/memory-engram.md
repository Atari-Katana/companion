# Design Spec: `crates/memory` (`jamjet-engram` Integration)

## 1. Responsibilities & Boundaries
- Embeds `jamjet-engram =0.5.0` (lib name `engram`) directly in-process (no external Engram MCP daemon).
- Enforces strict per-persona isolation via `engram::Scope::user("dreadnought", persona_id.to_string())`.
- Bridges `engram::LlmClient` to `crates/engine` (`DreadnoughtClient`) and implements persistent, scope-isolated vector storage (`ScopedSqliteVectorStore`) to resolve `EmbeddedVectorStore` limitations discovered in Phase 0 (ADR-004).

## 2. Addressing `jamjet-engram 0.5.0` Source Findings (ADR-004 & ADR-009)

1. **Scope Isolation & Vector Persistence (`ScopedSqliteVectorStore`):**
   - `engram::vector_embedded::EmbeddedVectorStore` does not persist across restarts, ignores `VectorFilter.scope` in `search()`, and wipes all scopes in `delete_by_scope()`.
   - `ScopedSqliteVectorStore` implements `engram::VectorStore` backed by table `engram_vectors` in `crates/storage`:
     - On startup, hydrates an in-memory `RwLock<HashMap<String, Vec<VectorEntry>>>` partitioned by `scope_key` (`"{org_id}:{user_id}"`).
     - `upsert(id, embedding, metadata)`: extracts `scope_key` from metadata (or `fact_store` lookup), writes atomically to SQLite `engram_vectors` and the partitioned in-memory map.
     - `search(query, filter, top_k)`: restricts cosine similarity strictly to the partition matching `filter.scope` (never scans or leaks across personas).
     - `delete_by_scope(scope)`: executes `DELETE FROM engram_vectors WHERE scope_key = ?` and removes only that persona's partition.
2. **Embedding Provider (Pending User Approval — ADR-009):**
   - Because Dreadnought has no `/v1/embeddings` endpoint and GPU constraints prohibit loading local neural weights unapproved, `crates/memory` accepts `Arc<dyn engram::EmbeddingProvider>`.
   - Proposed Option A: `DeterministicLexicalEmbedder` (CPU-only feature-hashed TF/n-gram normalized `f32` vectors, 0 MiB VRAM), working seamlessly alongside `engram`'s `SqliteFactStore::keyword_search` and `SqliteGraphStore` inside `HybridRetriever`.

## 3. 7-Stage Memory Lifecycle

1. **Pre-Turn Recall (`recall_for_turn`):**
   - Queries `HybridRetriever::search(user_message, &persona_scope, top_k)` + `Memory::list_facts` for high-salience/working-tier facts.
   - Strictly filters `fact.scope == persona_scope`.
2. **Context Assembly (`crates/context` coordination):**
   - Ranks recalled facts and formats provenance-tagged memory bullets (`[Memory | tier | timestamp]`).
3. **Token-Budget Enforcement:**
   - Uses `engram::CharTokenEstimator` (or exact model budget ratio) to cap injected memory tokens cleanly within the turn's memory allocation.
4. **Response Completion:**
   - Awaits assistant response finalization (never extracts from cancelled mid-sentence fragments unless configured, and never ingests `<think>` reasoning).
5. **Fact Extraction (`extract_turn_facts`):**
   - Runs asynchronously post-turn using `engram::ExtractionPipeline::new(dreadnought_llm_client, config)` when `crates/context`'s persistence classifier marks the turn as containing `Semantic`, `Episodic`, or `Relationship` content.
6. **Memory Storage & Conflict Checking:**
   - Embeds extracted facts, inserts into `SqliteFactStore`, `ScopedSqliteVectorStore`, and `SqliteGraphStore` (entities & relationships).
   - Preserves temporal validity (`valid_from`, `valid_until`, `superseded_by`) and `source` provenance (e.g., `conversation:{id}` or `library:{path}#chunk:{n}`).
7. **Scheduled Consolidation (`ConsolidationEngine` via Heartbeat):**
   - Runs every 5 minutes (300s subscriber) across personas with new activity, tracked via `ProgressService` when batch size exceeds threshold.
   - Executes `Decay`, `Promote`, `Dedup`, `Summarize`, `Reflect` per persona scope independently.
   - Emits `DomainEvent::MemoryConsolidated { persona_id, merged_count, status }` for Attention Beacons.
