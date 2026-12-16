# Implementation Journal

## Entry 001 — Phase 1 Complete (2026-12-16)
- Completed full workspace reconnaissance across all 17 crates in `/home/davidjackson/companion`.
- Documented capability-to-implementation map in `evaluation/ARCHITECTURE_MAP.md`, test methodology & scoring formula in `evaluation/TEST_STRATEGY.md`, and phased build plan in `evaluation/IMPLEMENTATION_PLAN.md`.
- Confirmed `crates/app` boots cleanly headless via `AppRuntime::start_with_config_path` and drains cleanly via `AppRuntime::shutdown()`, enabling a zero-production-diff NDJSON bridge crate (`crates/eval_bridge`).
- Confirmed Python `3.14.10`, `pytest`, `PyYAML`, `jsonschema`, and `/home/davidjackson/dreadnought/target/release/inference-serve` + `/home/davidjackson/models/Qwen3.5-9B-nvfp4.inference` are present.

## Entry 002 — Bridge, Harness, and 120-Scenario Corpus Complete (2026-12-16)
- Implemented `crates/eval_bridge` (`main.rs`, `protocol.rs`, `handlers_conv.rs`, `handlers_cognitive.rs`, `handlers_extra.rs`) under `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]`, zero warnings under `cargo clippy -- -D warnings`.
- Implemented Python 3 harness under `evaluation/companion_eval/` (`bridge.py`, `mock_dreadnought.py`, `scenarios.py`, `assertions.py`, `scoring.py`, `persistence.py`, `exec_steps.py`, `exec_checks.py`, `executors.py`, `reporting.py`, `runner.py`) with isolated temp workspaces and HTTP recording proxy.
- Authored and schema-validated 120 scenarios (`conversation: 20`, `memory: 25`, `cove: 20`, `emotional: 20`, `context: 20`, `integration: 15`) plus 6 unit/e2e pytest self-tests (`6 passed`).

## Entry 003 — Diagnostics, Triage, and Harness/Scenario Fixes (2026-12-16)
- Triaged initial Mode A run (`20261216T063008Z_deterministic`) to separate harness/scenario issues from genuine Companion defects:
  - Fixed `crates/eval_bridge/src/handlers_conv.rs` (`handle_send_message`) to correlate `MessageAdded(user)` -> `TurnStarted(turn_id)` -> terminal event on that exact `turn_id` rather than catching an earlier cancelled turn's `StreamCancelled`.
  - Fixed `crates/eval_bridge/src/handlers_extra.rs` (`handle_context_assemble`) to support optional `pending_user_text` simulating pre-reply `turn_runner` assembly.
  - Fixed `evaluation/companion_eval/exec_checks.py` (`_check_var_condition`) variable dereferencing.
  - Updated `MEM-002.yaml` & `INT-001.yaml` (`context_classify` mock rule + 1500ms wait), `MEM-019.yaml`, `CTX-001/003/004/011/017.yaml` (`pending_user_text` and exceeding the 384-token budget in `CTX-003`).
- Re-ran all 15 targeted scenarios (`15/15` PASS) and `pytest evaluation/tests -v` (`6/6` PASS). Preserved all 10 genuine Companion failure scenarios unmodified.

## Entry 004 — Modes A, C, and Live Mode B Executed (2026-12-16)
- **Mode A (`20261216T063815Z_deterministic`):** `120/120` scenarios in `170.39s` -> `214/227` PASS, `13` FAIL across 10 genuine Companion defects (`CONV-009`, `CTX-005`, `CTX-013`, `CTX-014`, `EMO-006`, `EMO-007`, `EMO-016`, `MEM-003`, `MEM-006`, `MEM-018`), `0` BLOCKED, `0` SKIPPED (`100.0%` coverage).
- **Mode C (`20261216T064115Z_stress`):** `10/120` stress scenarios in `22.47s` -> `22/22` PASS, `0` FAIL (`205` non-stress assertions skipped).
- **Mode B (`20261216T064344Z_live`):** Started `inference-serve` (`Qwen3.5-9B-nvfp4`, `max_model_len: 8192`) on `http://127.0.0.1:13379` (`78.0s` startup). Executed `29/120` live scenarios in `147.65s` -> `60/227` PASS, `11` FAIL, `1` PARTIAL, `155` SKIPPED. Confirmed `MEM-006` supersession defect reproduces against live inference too; verified `inference-serve` process terminated cleanly afterward.
