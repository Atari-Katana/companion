# Companion MGI — Test & Evaluation Results (Post-Audit Final)

## 1. Deterministic Suite Comparison (`5e229b8` Baseline vs Final MGI)

| Metric / Capability | Pre-MGI Baseline (`5e229b8`) | Final MGI (`--all`, `/tmp/mgi_post_audit_all2`) | Notes |
|---|---:|---:|---|
| Scenarios Executed | `120 / 120` | `152 / 152` | Added `32` `memory_grounding` scenarios |
| Assertions Passed / Failed | `212 PASS / 18 FAIL` | `279 PASS / 8 FAIL` | Zero regressions; `-10` failures eliminated (`+67` passing assertions) |
| `context` | `86.17%` (CRITICAL) | **`100.0%` STRONG (28/28)** | `CTX-005`, `CTX-013` (7/7), `CTX-014` all PASS |
| `integration` | `93.24%` (CRITICAL) | **`100.0%` STRONG (34/34)** | `INT-001` & `INT-013` PASS |
| `memory` | `92.47%` STRONG | **`98.63%` STRONG (41/41)** | `MEM-003`, `MEM-006`, `MEM-018` PASS; pre-existing `MEM-012` fail |
| `memory_grounding` | N/A | **`100.0%` STRONG (57/57)** | `32/32` executed, `0` failed |
| `conversation` | `97.58%` STRONG | `97.58%` STRONG (61/61) | Pre-existing `CONV-009` fail (`2` assertions) |
| `cove` | `97.28%` STRONG | `97.28%` STRONG (39/39) | Pre-existing `COVE-011`, `COVE-016` fails |
| `emotional` | `89.66%` PARTIAL | `89.66%` PARTIAL (27/27) | Pre-existing `EMO-006`, `EMO-007`, `EMO-016` fails |

## 2. Live Cognitive Evaluation (`Qwen3.5-9B` via Dreadnought at `http://127.0.0.1:1234`)

Live results are reported strictly separately from deterministic orchestration:
- **`--mode live --suite memory_grounding`** (`/tmp/mgi_post_audit_live/20261218T010441Z_live`):
  - `10 / 32` scenarios executed (`22` deterministic-only scenarios skipped honestly)
  - **`23 PASS / 0 FAIL / 0 BLOCKED / 34 SKIPPED`** (`100.0` on executed assertions)
- **`--mode live --scenario MEM-006`** (`/tmp/mgi_post_audit_live_mem006/20261218T010535Z_live`):
  - **`1 / 1` executed, `2 PASS / 0 FAIL`** (Baseline pre-MGI `MEM-006` live FAILED `mem006_old_superseded`)

## 3. All 14 MGI Metrics (Deterministic vs Live Separated)

| MGI Metric | Polarity | Deterministic (`32/32` det) | Live (`Qwen3.5-9B`, `10/32` live) |
|---|---|---:|---:|
| `memory_extraction_precision` | Higher is better | `100.0%` (`3.0/3`) | `100.0%` (`2.0/2`, `1` skipped) |
| `memory_extraction_recall` | Higher is better | `100.0%` (`2.0/2`) | `100.0%` (`1.0/1`, `1` skipped) |
| `retrieval_precision` | Higher is better | `100.0%` (`7.0/7`) | `100.0%` (`2.0/2`, `5` skipped) |
| `retrieval_recall` | Higher is better | `100.0%` (`4.0/4`) | `100.0%` (`1.0/1`, `3` skipped) |
| `supersession_accuracy` | Higher is better | `100.0%` (`5.0/5`) | `100.0%` (`3.0/3`, `2` skipped) |
| `temporal_consistency` | Higher is better | `100.0%` (`8.0/8`) | `100.0%` (`3.0/3`, `5` skipped) |
| `provenance_retention` | Higher is better | `100.0%` (`12.0/12`) | `100.0%` (`4.0/4`, `8` skipped) |
| `unsupported_autobiographical_claim_rate` | Lower is better | `0.0%` (`0.0/4`) | `0.0%` (`0.0/3`, `1` skipped) |
| `contradiction_rate` | Lower is better | `0.0%` (`0.0/6`) | `0.0%` (`0.0/1`, `5` skipped) |
| `inference_as_fact_rate` | Lower is better | `0.0%` (`0.0/9`) | `unavailable` (`0/0`, `9` det-only skipped) |
| `appropriate_uncertainty_rate` | Higher is better | `100.0%` (`3.0/3`) | `100.0%` (`2.0/2`, `1` skipped) |
| `memory_grounded_answer_accuracy` | Higher is better | `100.0%` (`4.0/4`) | `100.0%` (`2.0/2`, `2` skipped) |
| `verification_detection_rate` | Higher is better | `100.0%` (`3.0/3`) | `unavailable` (`0/0`, `3` det-only skipped) |
| `false_verification_rate` | Lower is better | `0.0%` (`0.0/3`) | `0.0%` (`0.0/2`, `1` skipped) |

## 4. Controlled Corpus Retrieval & Latency Benchmarks

- **`mgi_retrieval_tests` (Post-Audit):**
  - `corpus = 100`: `recall@5 = 5/5`, `total_ms = 14.06 ms`
  - `corpus = 1,000`: `recall@5 = 5/5`, `total_ms = 28.31 ms`
  - `corpus = 5,000`: `recall@5 = 5/5`, `total_ms = 53.71 ms`
- **Bridge Latency & Memory (`debug_bridge_bench` Wave 3):** `extract_mean_ms = 61.02`, `recall_100_bge_ms = 107.67`, `context_assemble_ms = 66.74`, `turn_unverified_ms = 307.62`, `turn_verified_ms = 449.85`, `cove_overhead_ms = 142.23`, `db_delta_100_facts_bytes = 1,921,024`.

## 5. Rust Workspace, Clippy & Python Harness

- `cargo fmt --all -- --check`: PASS (`0` `.rs`/`.md`/`.toml`/`.sh` files `> 500` lines).
- `CARGO_BUILD_JOBS=2 cargo clippy -j 2 --workspace --all-targets --all-features -- -D warnings`: PASS (`0` warnings).
- Workspace `--lib` + all crate integration test suites (`companion-core`..`companion-library`, `companion-ui`, `companion`): PASS (`0` failures, including `companion-library --test repro_wave2_library` 9/9 and `companion-verify` 11/11).
- `python3 -m pytest evaluation/tests/test_framework.py`: **7 passed**.
