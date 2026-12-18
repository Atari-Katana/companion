# Companion MGI — Final Engineering Report

## 1. Executive Summary
Companion's Memory-to-Generation Integrity (MGI) initiative identified and resolved the structural causes of memory-induced hallucination without replacing `jamjet-engram`, bypassing `EventBus`/`AppRuntime`/`PersonaManager`/`ConversationCoordinator`, or degrading persona voice. Deterministic evaluations improved from `212 PASS / 18 FAIL` (`120` baseline scenarios) to `279 PASS / 8 FAIL` across `152` scenarios (`+67` passing assertions, zero regressions against pre-existing baseline fails), achieving **`100.0%` STRONG** across `context` (`28/28`), `integration` (`34/34`), and the new `32`-scenario `memory_grounding` suite (`57/57`). Live `Qwen3.5-9B` validation passed `MEM-006` (`2/2`, previously failing) and all `10/10` live-compatible `MGI-*` scenarios (`23/23` executed assertions, `22` deterministic-only skipped). Independent adversarial auditor Agent 12 returned **`APPROVE`**.

## 2. Confirmed Root Causes
1. **Unattributed Engram Extraction:** Legacy `Memory::add_messages` mixed assistant speculation, questions, and hypotheticals into `Knowledge`-tier facts.
2. **Supersession & Historical Resurrection (`MEM-006`):** Engram updates lacked atomic attribute supersession (`invalid_at`, `superseded_by`), `engram_vectors` lacked `is_historical`, and `op_summarize` overwrote `facts.metadata`.
3. **Brittle Classifier & Cancellation Loss (`MEM-003`, `MEM-018`, `CTX-013`, `INT-001`):** Narrow Tier-1 heuristics dropped ordinary durable facts; `ActiveTaskContext` extracted scratchpad turns; post-turn `bg_cancel` aborted local commits.
4. **Context & Affect Contamination (`CTX-005`, `CTX-014`):** Aborted turn pairs entered prompt & CoVe history; `MemoryDirected` emotion prose hinted `"shared past context"` even with empty recall; `EmotionShift` signals leaked into context; long-session compaction evicted key user turns.
5. **CoVe Step 3 & Consolidation Laundering:** Step 3 lacked epistemic filtering (`Inferred`/`LegacyUnverified`/`AgentToolAsserted`), and `op_decay`/`op_summarize` risked compounding decay and confidence inflation.
6. **Exposed Latent PDF Cap Bug (`LIB-CAP`):** Fixing `recall_library` (M4) surfaced that `crates/library/src/ingest.rs` swallowed `lopdf::DecompressError::MemoryLimitExceeded` instead of stopping at 16 MiB.

## 3. Previously Existing Architectural Strengths
- Modular crate separation (`core`, `storage`, `memory`, `context`, `emotion`, `signals`, `verify`, `agents`, `app`, `eval_bridge`).
- Pre-existing CoVe blind Step 3 architecture, transactional SQLite migrations in `Database::open`, `PersonaId` scoping, and deterministic+live Python evaluation framework (`Modes A/B/C`).

## 4. New Architecture & Data Contracts
- **Orthogonal Epistemic & Authority Model (`crates/core/src/epistemic.rs`):** `EpistemicStatus::{Explicit, Verified, Inferred, Hypothetical, Unknown}` with confidence ceilings `[1.00, 0.98, 0.75, 0.45, 0.50]` and `AuthorityTier::{UserExplicit(50), VerifiedEvidence(40), AgentToolAsserted(25), ModelInferred(20), HypotheticalSpeculative(10), LegacyUnverified(5), Unknown(0)}` completely independent of the 7 `PersistenceCategory` values.
- **Temporal & Conflict Contracts:** Atomic `commit_fact_atomically` distinguishes updates/corrections (`supersede`) from ambiguous contradictions (`memory_conflicts`) while preserving full historical state (`recall_as_of`, `list_fact_history`, `get_supersession_chain`).
- **Memory-to-Context & CoVe Contracts:** Stratified `RecallBundle` (`current`, `historical`, `open_conflicts`) feeds typed prompt sections and CoVe Step 3 (`is_step3_authoritative`), outputting 6-way `ClaimVerificationOutcome` and `VerificationStatus::{Completed, FailedSafeQualified, SkippedNoClaims, Cancelled}`.

## 5. Files Changed (Summary Across 61 Modified + New MGI Files)
- **Domain & Storage:** `crates/core/src/{epistemic,epistemic_history,verify,lib,tuning/config_extra}.rs`; `crates/storage/migrations/008_mgi_epistemic_temporal.sql`; `crates/storage/src/{pool,repo_mgi,repo_mgi_codec,repo_mgi_backfill,repo_verify,repo_persona,repo_signals,lib}.rs`.
- **Memory & Library:** `crates/memory/src/{epistemic,extraction,llm_adapter,retrieval,service,service_mgi,temporal,temporal_queries,temporal_store,vector_store,vector_store_ops,consolidation,consolidation_synth,error,lib}.rs`; `crates/library/src/ingest.rs`.
- **Context, Emotion, Signals, Agents, Verify & App:** `crates/context/src/{assembler,assembler_tests,classifier,evidence_format,history,lib}.rs`; `crates/emotion/src/prompt.rs`; `crates/signals/src/engine.rs`; `crates/agents/src/tools/memory.rs`; `crates/verify/src/{memory_grounding,helpers,pipeline,lib}.rs`; `crates/app/src/{agent_runner,turn_lifecycle,turn_perf,turn_runner,verify_runner}.rs`.
- **Evaluation & Tests:** `crates/eval_bridge/src/{main,handlers_cognitive,handlers_extra,handlers_mgi}.rs`; `evaluation/companion_eval/{assertions,exec_checks,exec_steps,executors,mgi_checks,mgi_metrics,mock_dreadnought,reporting,runner,scoring}.py`; `evaluation/schemas/scenario.schema.json`; `evaluation/run.py`; `32` `evaluation/scenarios/memory_grounding/MGI-*.yaml`; unit/integration test files across `core`, `storage`, `memory`, `context`, `verify`, `app`, `ui`, and `evaluation/tests/test_framework.py`.

## 6. Database Migrations (`crates/storage/migrations/008_mgi_epistemic_temporal.sql`)
- Extends `engram_vectors` with `is_historical`; creates `memory_fact_provenance`, `memory_evidence_links`, `memory_transitions` (enforcing `from_fact_id != to_fact_id`), `memory_conflicts`, and `verification_claim_links`; extends `message_verifications` with `schema_version`, `epistemic_verdict`, `grounded_claim_count`, `unverified_claim_count`, `contradiction_count`.
- Runs transactionally in `Database::open`; startup backfill idempotently tags legacy rows without recoverable provenance as `Unknown`/`LegacyUnverified` (`legacy_unverified = 1`), never `Explicit`.

## 7. New Functionality
- Clause-level `EpistemicExtractor`, atomic supersession & conflict tracker, dual-partition vector store, hybrid single-embed retrieval + `RecallBundle`, `filter_history_records`, high-entropy evicted excerpts, `EPISTEMIC_GROUNDING_INSTRUCTIONS`, CoVe memory-grounding checks + `verification_claim_links`, safe N:1 lineage consolidation, `9` bridge RPCs, and `32` `MGI-*` scenarios.

## 8 & 9. Reproduced & Corrected Defects
- Reproduced and fixed: `MEM-003`, `MEM-006`, `MEM-018`, `CTX-005`, `CTX-013`, `CTX-014`, `INT-001`, plus internal defects `MGI-DEF-001`..`MGI-DEF-016`, Agent 12 `AUD-C1..C5`, `AUD-H1..H5`, `AUD-M1..M4`, and `LIB-CAP` (`ingest.rs`).

## 10, 11 & 12. Test Results, MGI Metrics & Deterministic vs Live Separation
- `bash scripts/verify.sh`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, all workspace `--lib` and crate integration tests (`repro_wave2_library` 9/9, `companion-verify` 11/11), and `pytest` (`7/7`) pass (re-verified in Step 5 before commit).
- **Deterministic `--suite memory_grounding`:** `32/32` executed, **`57/57 PASS`** (`14/14` metrics at `100.0%` positive / `0.0%` negative).
- **Deterministic `--all`:** `152/152` executed, **`279 PASS / 8 FAIL`** (pre-existing only: `CONV-009`, `COVE-011`, `COVE-016`, `EMO-006`, `EMO-007`, `EMO-016`, `MEM-012`).
- **Live `Qwen3.5-9B` (`--suite memory_grounding`):** `10/32` executed (`22` deterministic-only skipped), **`23 PASS / 0 FAIL / 34 SKIPPED`** (`12` metrics measured `100.0%` / `0.0%`; `inference_as_fact_rate` & `verification_detection_rate` reported `unavailable`); live `MEM-006`: **`2/2 PASS`**.

## 13. Performance Comparisons
- `mgi_retrieval_tests`: `recall@5 = 5/5` at `100 / 1,000 / 5,000` memories in **`14.06 / 28.31 / 53.71 ms`** (`< 54 ms` at 5k scale).
- `debug_bridge_bench`: `extract_mean = 61.02 ms`, `recall_100_bge = 107.67 ms`, `context_assemble = 66.74 ms`, `turn_unverified = 307.62 ms`, `turn_verified = 449.85 ms`, `cove_overhead = 142.23 ms`, `db_delta_100_facts = 1,921,024 bytes`.

## 14, 15 & 16. Remaining Limitations, Audit Findings & Future Work
- Detailed Agent 12 `REJECT` -> `APPROVE` disposition & 6 non-blocking Low residual items (e.g., `HISTORICAL / SUPERSEDED | CONFLICT` suffix match, `recall_library` `by_id` projection, `MemoryStoreTool` schema doc note) are recorded in [FINAL_AUDIT.md](file:///home/davidjackson/companion/engineering/mgi/FINAL_AUDIT.md). Pre-existing non-MGI baseline failures (`CONV-009`, `COVE-011`, `COVE-016`, `EMO-006`, `EMO-007`, `EMO-016`, `MEM-012`) remain untouched outside MGI scope.
- **Reproducible Verification Commands:**
  - `CARGO_BUILD_JOBS=2 bash scripts/verify.sh`
  - `python3 -m pytest evaluation/tests/test_framework.py`
  - `python3 evaluation/run.py --mode deterministic --suite memory_grounding`
  - `python3 evaluation/run.py --mode live --suite memory_grounding --live-url http://127.0.0.1:1234 --live-model Qwen3.5-9B`
- **Commit Traceability:** Baseline `5e229b8` -> final MGI commit on `main` (recorded in final delivery output and `git log -1`).
