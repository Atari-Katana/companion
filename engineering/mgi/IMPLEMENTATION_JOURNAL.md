# Companion MGI — Implementation Journal

## Entry 1 — 2026-12-17T20:44Z–20:59Z | Phase 1 Baseline & Phase 2 Multi-Agent Synthesis
- **Responsible:** Principal Architect + Agents 1–12
- **Commit:** `5e229b8` (`main...origin/main`), `rustc 1.99.1`, inference endpoint `http://127.0.0.1:1234` (`Qwen3.5-9B`).
- **Baseline Verification Executed:**
  1. `bash scripts/verify.sh`: failed Gate 1 (`cargo fmt --all -- --check` diffs from `5e229b8`).
  2. `cargo clippy --workspace --all-targets --all-features -- -D warnings`: failed 1 pre-existing lint in `crates/app/src/turn_perf.rs:360` (`record_memory_persistence` 8/7 args).
  3. `cargo test --workspace --lib`: **40 passed, 0 failed** across all 18 crates.
  4. `python3 -m pytest evaluation/tests/`: **6 passed in 7.06s**.
  5. `python3 evaluation/run.py --mode deterministic --all --results-dir /tmp/mgi_baseline_eval`: `120/120` executed, **212 PASS, 18 FAIL** (`context`: 86.17 CRITICAL FAILURE [`CTX-005`, `CTX-013` 3/7, `CTX-014`]; `integration`: 93.24 CRITICAL FAILURE [`INT-001`]; `memory`: 92.47 STRONG with `MEM-003`, `MEM-006`, `MEM-018` FAIL; `conversation`: 97.58 [`CONV-009`]; `cove`: 97.28 [`COVE-011`, `COVE-016`]; `emotional`: 89.66 [`EMO-006`, `EMO-007`, `EMO-016`]).
  6. `python3 evaluation/run.py --mode live --scenario MEM-006 --live-url http://127.0.0.1:1234 --results-dir /tmp/mgi_baseline_eval`: **FAIL** (`mem006_three_present` PASS, `mem006_old_superseded` FAIL — `Qwen3.5-9B` extracted `"Sommerfeld station has three platforms"`, both 2-platform and 3-platform facts recalled together).
- **Architectural Decisions (Incorporating Agent 12 Pre-Implementation Audit):**
  - Adopted Companion-owned SQLite sidecar (`008_mgi_epistemic_temporal.sql`) with zero FKs to Engram `facts` (`Database::open` precedes `SqliteFactStore::migrate`).
  - Added `engram_vectors.is_historical` column so active/historical vector partitions survive restarts without joining `facts` in `ScopedSqliteVectorStore::open`.
  - Replaced `Memory::add_messages` and `SqliteFactStore::keyword_search` with Companion-owned `EpistemicExtractor`, single-transaction `commit_fact_atomically` under `write_gate`, and safe `OR`-joined FTS5 queries.
  - Filtered `memory_store` out of `verify_runner.rs::format_tool_evidence`, added clause-level quote/hypothetical/negation verification, preserved `"You are a memory extraction engine"` in extraction prompts for `mock_dreadnought.py` compatibility, and guarded `MemoryDirected` emotion prose after recall.

## Entry 2 — 2026-12-17T21:39Z | Wave 1 Completion (Phases 2–3: Core, Storage, Memory, Temporal Supersession)
- **Responsible:** Principal Architect + Execution Wave 1
- **Files Changed:** `crates/core/src/{epistemic.rs,epistemic_history.rs,lib.rs}`, `crates/core/tests/epistemic_tests.rs`, `crates/storage/migrations/008_mgi_epistemic_temporal.sql`, `crates/storage/src/{pool.rs,repo_verify.rs,repo_mgi_codec.rs,repo_mgi.rs,repo_mgi_backfill.rs,repo_persona.rs,lib.rs}`, `crates/storage/tests/{acceptance_wave3_storage.rs,mgi_storage_tests.rs}`, `crates/memory/src/{epistemic.rs,extraction.rs,llm_adapter.rs,service.rs,service_mgi.rs,temporal.rs,temporal_queries.rs,temporal_store.rs,vector_store.rs,vector_store_ops.rs,error.rs,lib.rs}`, `crates/memory/tests/mgi_temporal_tests.rs`, `crates/app/src/turn_perf.rs`, `crates/app/examples/perf_suite/{main.rs,workloads_baseline.rs,workloads_memory.rs}`.
- **Problem Addressed:** `MEM-006`, `MGI-DEF-003`, `MGI-DEF-005`, `MGI-DEF-006`, `MGI-DEF-015`.
- **Tests & Checks Executed:**
  - `cargo fmt --all -- --check`: PASS (all modified `.rs`/`.md` files `<= 476` lines).
  - `cargo test -p companion-core -p companion-storage -p companion-memory`: PASS (`companion-core` 17 passed, `companion-storage` 19 passed, `companion-memory` 31 passed, 0 failed).
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: PASS (0 warnings).
  - `python3 evaluation/run.py --scenario MEM-006 --mode deterministic`: PASS (2/2 assertions, `2.46s`).
  - `python3 evaluation/run.py --scenario MEM-006 --mode live --live-url http://127.0.0.1:1234` (`Qwen3.5-9B`): PASS (2/2 assertions, `5.49s`).

## Entry 3 — 2026-12-17T23:31Z | Wave 2 Completion (Phases 4–6: Classifier, Retrieval, Context, Emotion, CoVe, Consolidation, INT-001)
- **Responsible:** Principal Architect + Execution Wave 2
- **Files Changed:** `crates/core/src/{verify.rs,lib.rs,tuning/config_extra.rs}`, `crates/context/src/{classifier.rs,history.rs,evidence_format.rs,assembler.rs,assembler_tests.rs,lib.rs}`, `crates/memory/{Cargo.toml,src/{retrieval.rs,consolidation.rs,consolidation_synth.rs,extraction.rs,service.rs,service_mgi.rs,lib.rs}}`, `crates/emotion/src/prompt.rs`, `crates/verify/src/{memory_grounding.rs,helpers.rs,pipeline.rs,lib.rs}`, `crates/app/src/{verify_runner.rs,turn_perf.rs,turn_runner.rs,turn_lifecycle.rs,agent_runner.rs}`, `crates/eval_bridge/src/handlers_extra.rs`, `crates/ui/tests/{repro_wave4_ui.rs,acceptance_wave4_ui.rs,ui_tests.rs}`, and MGI test suites (`mgi_classifier_tests`, `mgi_retrieval_tests`, `mgi_context_tests`, `mgi_verify_tests`, `mgi_consolidation_tests`, `mgi_extraction_tests`).
- **Problems Addressed:** `MEM-003`, `MEM-018`, `CTX-005`, `CTX-013`, `CTX-014`, `INT-001`, `MGI-DEF-001`, `MGI-DEF-002`, `MGI-DEF-004`, `MGI-DEF-007`..`MGI-DEF-014`.
- **Key Decisions:**
  - Scoped `bg_cancel` in `extract_turn_facts_with_context_cancellable` strictly around `llm.structured_output(...)` so once Dreadnought responds, local clause grounding, BGE embedding, and single-TX SQLite commit complete cleanly (`INT-001`).
  - Reconciled `PersistenceClassifier` Tier-1/Tier-2 routing (`classify_only_when_uncertain: true`), `RecallBundle` dual-partition retrieval, `format_evidence_bundle` provenance sections + evicted extractive excerpts, aborted-turn history filtering, CoVe blind Step 3 + `ClaimVerificationResult`, fail-closed `FailedSafeQualified`, and Companion-owned lineage-preserving consolidation.
- **Tests & Evaluations Executed:**
  - `cargo fmt --all -- --check` & `<= 500` line check: PASS.
  - `cargo clippy -j 2 --workspace --all-targets --all-features -- -D warnings`: PASS (0 warnings).
  - Workspace `--lib`, all crate integration suites, `companion-ui` (36/36), and `companion --tests`: PASS.
  - `cargo test -j 2 -p companion-memory --test mgi_extraction_tests`: PASS (2/2).
  - Targeted deterministic evals (`MEM-003`, `MEM-006`, `MEM-018`, `CTX-005`, `CTX-013` 7/7, `CTX-014`, `INT-001` 2/2): **7/7 scenarios PASS**.
  - Full 120-scenario deterministic suite (`/tmp/mgi_wave2_full/20261217T232810Z_deterministic`): **120/120 executed, 222 PASS, 8 FAIL** (up from baseline 212 PASS / 18 FAIL; 0 regressions — all 8 remaining failures were pre-existing baseline failures `CONV-009`, `COVE-011`, `COVE-016`, `EMO-006`, `EMO-007`, `EMO-016`, `MEM-012`).

## Entry 4 — 2026-12-18T00:06Z | Wave 3 Complete (`memory_grounding` Suite, Live `Qwen3.5-9B`, Benchmarks)
- **Responsible:** Principal Architect + Agent 11 + Evaluation Bridge
- **Files Changed:** `crates/eval_bridge/{Cargo.toml,src/{main.rs,handlers_cognitive.rs,handlers_extra.rs,handlers_mgi.rs}}`, `crates/memory/src/{service_mgi.rs,temporal_store.rs}`, `evaluation/schemas/scenario.schema.json`, `evaluation/run.py`, `evaluation/companion_eval/{assertions.py,exec_steps.py,exec_checks.py,mgi_checks.py,mgi_metrics.py,executors.py,scoring.py,runner.py,reporting.py,mock_dreadnought.py}`, `evaluation/tests/test_framework.py`, `evaluation/scenarios/memory_grounding/MGI-001.yaml`..`MGI-032.yaml`.
- **Tests & Evaluations Executed (Pre-Audit Wave 3):**
  - `pytest evaluation/tests/test_framework.py`: **7 passed**.
  - Deterministic `--suite memory_grounding`: `32/32` executed, **57 PASS, 0 FAIL** (`100.0 STRONG`).
  - Deterministic `--all`: `152/152` executed, **279 PASS, 8 FAIL** (0 regressions vs baseline).
  - Live `Qwen3.5-9B` `--suite memory_grounding`: `10/32` executed (`22` det-only skipped), **23 PASS, 0 FAIL**.
  - `mgi_retrieval_tests`: `corpus=100/1000/5000` `recall@5=5/5` (`16.18ms / 30.33ms / 56.49ms`); `debug_bridge_bench`: `extract_mean=61.02ms`, `recall_100=107.67ms`, `context_assemble=66.74ms`, `cove_overhead=142.23ms`.

## Entry 5 — 2026-12-18T00:08Z–01:09Z | Agent 12 Independent Adversarial Audit (`REJECT` -> Remediations -> `APPROVE`)
- **Responsible:** Agent 12 (Independent Adversarial Auditor) + Principal Architect Remediation
- **Audit Finding & Dispositions:** Initial audit returned `REJECT` with C1–C5, H1–H5, and M1–M4 findings. All 14 findings were resolved across `companion-{core,storage,memory,context,verify,agents,signals,app,eval-bridge}`, `evaluation/companion_eval/executors.py`, and `crates/library/src/ingest.rs` (M4's improved `recall_library` exposed a latent bug where `ingest.rs` swallowed `lopdf::DecompressError::MemoryLimitExceeded` instead of stopping at the 16 MiB PDF cap).
- **Post-Remediation Verification Observed:**
  - `cargo fmt --all -- --check` + 0 files > 500 lines; `cargo clippy -j 2 --workspace --all-targets --all-features -- -D warnings`: PASS (0 warnings).
  - Full Rust workspace `--lib` and crate integration test suites (`repro_wave2_library` 9/9, `companion-verify` 11/11, `companion-ui`, `companion`): PASS (0 failures).
  - `pytest evaluation/tests/test_framework.py`: **7 passed**.
  - Deterministic `--suite memory_grounding`: `32/32` executed, **57 PASS, 0 FAIL** (`100.0 STRONG`).
  - Deterministic `--all`: `152/152` executed, **279 PASS, 8 FAIL** (only pre-existing `CONV-009, COVE-011, COVE-016, EMO-006, EMO-007, EMO-016, MEM-012`; `context=100.0`, `integration=100.0`, `memory_grounding=100.0`).
  - Live `Qwen3.5-9B` `--suite memory_grounding`: `10/32` executed (`22` skipped), **23 PASS, 0 FAIL**; live `MEM-006`: `1/1` executed, **2 PASS, 0 FAIL**.
  - `mgi_retrieval_tests`: `corpus=100/1000/5000` `recall@5=5/5` (`14.06ms / 28.31ms / 53.71ms`).
  - Agent 12 Independent Re-Audit (`dce86539-3541-40db-8549-511a505b34f2`): **Verdict: APPROVE** (6 non-blocking Low residual observations logged in `FINAL_AUDIT.md`).
