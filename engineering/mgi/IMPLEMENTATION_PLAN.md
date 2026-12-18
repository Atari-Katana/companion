# Companion MGI — Implementation Plan

## Execution Waves

### Wave 1 — Phase 1 Baseline, Phase 2 Design & Phase 3 Canonical Memory Integrity
1. **Baseline hygiene & Phase 2 artifacts**:
   - Fix baseline `clippy` (`crates/app/src/turn_perf.rs:360`) and `cargo fmt`.
   - Record Phase 1 deterministic + live baseline metrics and write `engineering/mgi/{ARCHITECTURE,PROBLEM_REGISTER,DATA_CONTRACT,IMPLEMENTATION_PLAN,IMPLEMENTATION_JOURNAL,BENCHMARK_HISTORY}.*`.
2. **Phase 3A — Domain Contract (`crates/core/src/epistemic.rs`, `crates/core/tests/epistemic_tests.rs`)**:
   - Implement `EpistemicStatus`, `AuthorityTier`, `ExtractionMethod`, `ConfidenceSource`, `TemporalValidityKind`, `MemoryProvenanceRecord` with `validate_and_normalize` and `can_supersede`, plus transition/link/conflict records.
3. **Phase 3B — Storage & Migrations (`crates/storage/`)**:
   - Add `008_mgi_epistemic_temporal.sql`, register v8 in `pool.rs` with explicit error rollback, switch `repo_verify.rs` to `ON CONFLICT DO UPDATE` + `verification_claim_links`, create `repo_mgi.rs` (`MemoryIntegrityRepository`), wire `delete_scope_in_tx` into `repo_persona.rs`, update `acceptance_wave3_storage.rs`, and add `mgi_storage_tests.rs`.
4. **Phase 3C — Dual-Partition Vectors, Epistemic Extraction & Atomic Temporal Supersession (`crates/memory/`)**:
   - Split `ScopedSqliteVectorStore` into `active_partitions` + `historical_partitions` persisted via `engram_vectors.is_historical`.
   - Fix `llm_adapter.rs` JSON extraction; add `epistemic.rs` (clause-level quote/hypothetical/negation/assistant gating), `temporal.rs` (safe FTS5 helper, `classify_temporal_relation`, single-TX `commit_fact_atomically`), and `extraction.rs` (`EpistemicExtractor` replacing `Memory::add_messages` while preserving `"You are a memory extraction engine"`).
   - Wire into `service.rs` (`recall_as_of`, `list_fact_history`, `get_supersession_chain`, `list_open_conflicts`, `resolve_conflict`, legacy backfill on startup, `delete_persona_memory` & `rollback_fact_ids` cleanup) and verify `MEM-006` in deterministic & live modes.

### Wave 2 — Phases 4, 5 & 6: Classifier, Retrieval, Context, Emotion, Generation, CoVe & Consolidation
1. **Classifier & Post-Turn Plumb (`crates/context/src/classifier.rs`, `llm_tier.rs`, `crates/app/`)**:
   - Fix `MEM-003`, `MEM-018`, `CTX-013` (multi-filler ephemeral, expanded task/operational/permanent rules, substantive declarative facts excluding imperatives/hypotheticals/temporary cues, `ActiveTaskContext.should_extract = false`, `classify_only_when_uncertain = true`).
   - Plumb `user_message_id` and `user_timestamp` through `TurnFinalizer`/`PostTurnRequest` into `extract_turn_facts_with_context`.
   - Quarantine `MemoryStoreTool` (`Inferred`/`AgentToolAsserted(25)`) and exclude `memory_store` from `verify_runner.rs::format_tool_evidence`.
2. **Retrieval & Context Integrity (`crates/memory/src/retrieval.rs`, `crates/context/src/{assembler,history,epistemic}.rs`)**:
   - Single-embed hybrid Vector + FTS5 recall, BGE-calibrated similarity thresholds, semantic dedup, conflict detection, separate Persona vs Library sections, unified `TokenEstimator` plumbing, expanded `neutralize_control_tokens`, and all-or-nothing overflow fix.
   - Fix `CTX-005` via `eligible_history_records` (excluding errored/cancelled turn pairs while preserving DB rows) and `CTX-014` via query-guided high-entropy extractive compaction (preserving `CTX-003`).
3. **Emotion Separation, Generation & CoVe (`crates/emotion/`, `crates/signals/`, `crates/verify/`, `crates/ui/`)**:
   - Guard `MemoryDirected` on empty vs populated recall, hard-block `SignalKind::EmotionShift` in DB + engine paths, and inject `EPISTEMIC_GROUNDING_INSTRUCTIONS`.
   - Extend `crates/verify/` with `ClaimVerificationOutcome`, `bundle_to_evidence_pairs`, `recall_evidence_for_verify` (excluding `Inferred`/`Hypothetical`/`LegacyUnverified`/`AgentToolAsserted`, current prompt, and aborted turns), `VerifyConfig.enabled`, `needs_memory_grounding`, and `VerificationStatus::{SkippedNoClaims, FailedSafeQualified}`.
4. **Companion-Owned Consolidation (`crates/memory/src/{consolidation,consolidation_synth}.rs`)**:
   - Replace `engram::ConsolidationEngine` with paginated, monotonic-decay, authority-preserving, N:1 provenance-linked consolidation (`memory_evidence_links`).

### Wave 3 — Phases 7, 8 & 9: Evaluation (`memory_grounding`), Adversarial Audit, Final Verification & Delivery
1. Add `crates/eval_bridge/src/handlers_mgi.rs`, `evaluation/companion_eval/{mgi_checks,mgi_metrics}.py`, `32` `MGI-*` scenarios (`MGI-001`..`MGI-032`), and 14 separated MGI metrics; run deterministic (`--suite memory_grounding`, `--all`) and live `Qwen3.5-9B` evaluations + benchmarks.
2. Independent Agent 12 adversarial audit of all production changes, resolve all C1–C5, H1–H5, M1–M4 findings (+ exposed PDF cap bug), secure Agent 12 `APPROVE` sign-off, run `scripts/verify.sh` (all 8 gates), finalize docs & `FINAL_REPORT.md`, commit cleanly to `main`, and push to `origin/main`.
