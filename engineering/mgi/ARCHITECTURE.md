# Companion Memory-to-Generation Integrity (MGI) — Architecture

## 1. Mission & Architectural Principle

Companion's memory system previously treated all retrieved Engram facts as undifferentiated, high-authority context while delegating extraction, conflict detection, and consolidation to `jamjet-engram = 0.5.0` defaults. As memory breadth grew, assistant speculation, superseded states, low-similarity BGE noise, and consolidation summaries fed back into prompts and Chain of Verification (CoVe), causing hallucinations and temporal contradictions.

MGI aligns extraction, temporal storage, retrieval, context assembly, emotional separation, generation prompting, CoVe, consolidation, and evaluation around one invariant: **facts, inferences, hypotheses, historical states, and unknown information must remain distinct and traceable from ingestion through final response.**

## 2. System Topology (Companion-Owned Extensions Around `jamjet-engram 0.5.0`)

MGI preserves `jamjet-engram`, `EventBus`, `AppRuntime`, `PersonaManager`, and `ConversationCoordinator` contracts without introducing a competing memory engine:

1. **Epistemic & Temporal Contract (`crates/core/src/epistemic.rs`)**:
   - Orthogonal `EpistemicStatus` (`Explicit`, `Verified`, `Inferred`, `Hypothetical`, `Unknown`) independent of the 7 `PersistenceCategory` routing classes.
   - Ordered `AuthorityTier` (`UserExplicit(50) > VerifiedEvidence(40) > AgentToolAsserted(25) > ModelInferred(20) > HypotheticalSpeculative(10) > LegacyUnverified(5) > Unknown(0)`).
   - Hard per-status confidence ceilings and non-escalation invariants (`validate_and_normalize`).
2. **Sidecar Provenance, Transitions & Conflicts (`crates/storage/migrations/008_mgi_epistemic_temporal.sql`, `crates/storage/src/repo_mgi.rs`)**:
   - Companion-owned SQLite tables (`memory_fact_provenance`, `memory_evidence_links`, `memory_transitions`, `memory_conflicts`, `verification_claim_links`) + `engram_vectors.is_historical` + `message_verifications` epistemic columns.
   - Immune to `jamjet-engram`'s destructive `facts.metadata` overwrite in `op_summarize`.
   - Idempotent legacy backfill on startup marks pre-MGI facts without recoverable provenance as `Unknown` / `LegacyUnverified` (`legacy_unverified = true`), never `Explicit`.
3. **Dual-Partition Vector Store (`crates/memory/src/vector_store.rs`)**:
   - Splits RAM partitions into `active_partitions` (`is_historical = 0`) and `historical_partitions` (`is_historical = 1`), hydrated directly from `engram_vectors` so `vector_store_tests` works without `facts`.
   - Excludes superseded facts from ordinary current-state recall while preserving semantic `recall_as_of` and supersession-chain queries.
4. **Epistemic Extraction & Atomic Temporal Supersession (`crates/memory/src/extraction.rs`, `epistemic.rs`, `temporal.rs`)**:
   - Replaces `Memory::add_messages` with Companion-owned `EpistemicExtractor`: passes `assistant_text` strictly as non-extractable context, performs clause-level user-quote grounding (blocking hypotheticals, questions, and polarity inversions from `Explicit`), clamps confidence, and runs deterministic + conflict-aware supersession (`classify_temporal_relation`).
   - Commits `facts`, `engram_vectors`, `memory_fact_provenance`, `memory_transitions`, and `memory_conflicts` inside a single SQLite transaction under `ScopedSqliteVectorStore::write_gate`.
   - Companion-owned safe FTS5 search (`fts_search_scoped`) replaces Engram's unsafe `keyword_search`.
5. **Evidence-Aware Hybrid Retrieval & Context Contract (`crates/memory/src/retrieval.rs`, `crates/context/src/assembler.rs`, `history.rs`)**:
   - Single-embed hybrid Vector + FTS5 recall with backend-calibrated thresholds, deduplication, conflict detection, and separate Persona vs Library sections.
   - Turn-pair-aware `filter_history_records` fixes `CTX-005` by excluding failed/cancelled `User`/`Assistant` pairs from prompt history while retaining SQLite audit rows (`ConversationCoordinator` history contract preserved).
   - Query-guided high-entropy extractive compaction addresses `CTX-014` without leaking low-entropy padding (`CTX-003`), applying `neutralize_control_tokens` on evicted excerpts.
6. **Emotion Separation & Conversational Epistemic Prompting (`crates/emotion/src/prompt.rs`, `crates/context/src/{assembler,evidence_format}.rs`, `crates/signals/src/engine.rs`, `crates/storage/src/repo_signals.rs`)**:
   - Delimits `emotion_prose` as style/tone guidance only, clears `MemoryDirected` `"reflective of shared past context"` phrasing when `mem_block` is empty, and hard-blocks `SignalKind::EmotionShift` (`inject_into_context = false`, `kind_key != 'emotion_shift'`) from context/CoVe injection.
   - Injects `EPISTEMIC_GROUNDING_INSTRUCTIONS` plus warm, non-robotic epistemic grounding guidance into persona system prompts.
7. **Memory-Grounding CoVe Extension (`crates/verify/src/{pipeline,helpers,memory_grounding}.rs`, `crates/app/src/{turn_runner,verify_runner}.rs`)**:
   - Extends existing CoVe with 6-way `ClaimVerificationOutcome`, `recall_evidence_for_verify` + `bundle_to_evidence_pairs` (`is_step3_authoritative` excludes `Inferred`/`Hypothetical`/`LegacyUnverified`/`AgentToolAsserted` and strips current `user_text` + aborted/current `recent_history`), `needs_memory_grounding` trigger, `VerifyConfig.enabled`, `VerificationStatus::{SkippedNoClaims, FailedSafeQualified}`, and excludes `memory_store` from `format_tool_evidence`.
8. **Safe Consolidation (`crates/memory/src/{consolidation,consolidation_synth}.rs`)**:
   - Replaces `engram::ConsolidationEngine` with paginated, monotonic-decay, authority-preserving, N:1 provenance-linked summarization/reflection committed atomically under `write_gate` without inflating confidence or clobbering metadata.
9. **Evaluation (`evaluation/scenarios/memory_grounding/`, `crates/eval_bridge/src/handlers_mgi.rs`, `evaluation/companion_eval/{mgi_checks,mgi_metrics}.py`)**:
   - Adds `32` `memory_grounding` scenarios (`MGI-001`..`MGI-032` across Groups A–F + adversarial scenarios) and `14` MGI metrics separated into `deterministic_orchestration` vs `live_cognitive` alongside Modes A, B, and C.
