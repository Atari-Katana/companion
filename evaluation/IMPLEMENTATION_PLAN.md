# Companion Evaluation Implementation Plan

## Phase 1: Repository Reconnaissance & Architectural Docs
- Inspect `Cargo.toml`, `scripts/verify.sh`, and crates `{app,core,context,emotion,engine,memory,persona,storage,ui,verify}`.
- Publish `evaluation/ARCHITECTURE_MAP.md`, `evaluation/TEST_STRATEGY.md`, `evaluation/IMPLEMENTATION_PLAN.md`, and mirror/expand engineering records in `evaluation/engineering/`.

## Phase 2: Thin Rust Evaluation Bridge (`crates/eval_bridge`)
- Register `crates/eval_bridge` in root `Cargo.toml` without changing production crates.
- Implement NDJSON stdin/stdout RPC binary `companion-eval-bridge`:
  - `src/main.rs`: stdio loop, runtime holder, clean shutdown.
  - `src/protocol.rs`: typed RPC request/response structs and config builder for isolated temp dirs.
  - `src/handlers_conv.rs`: lifecycle, conversation CRUD, message submission/cancellation, event draining.
  - `src/handlers_cognitive.rs`: direct `EngramMemoryService`, `VerificationPipeline`/`VerifyRepository`, `PersonaManager`, `EmotionEngine`, and `ContextAssembler`/`PersistenceClassifier` hooks.
- Verify `cargo build -p companion-eval-bridge` and `cargo clippy -- -D warnings`.

## Phase 3: Python Harness Core (`evaluation/companion_eval/`)
- `schemas/scenario.schema.json` and `schemas/report.schema.json`.
- `config/default.yaml` and `config/evaluation_profiles.yaml`.
- Modules: `bridge.py`, `mock_dreadnought.py`, `scenarios.py`, `assertions.py`, `scoring.py`, `exec_steps.py`, `exec_checks.py`, `executors.py`, `persistence.py`, `reporting.py`, `runner.py`, plus `evaluation/run.py` CLI and `evaluation/README.md`.

## Phase 4: Data-Driven Scenario Corpus (`evaluation/scenarios/`)
- Author >= 120 substantive YAML scenarios across `conversation` (20), `memory` (25), `cove` (20), `emotional` (20), `context` (20), and `integration` (15).
- Validate every file against `schemas/scenario.schema.json`.

## Phase 5: Harness Tests & Execution (Modes A, B, C)
- Write and run `evaluation/tests/` pytest suite.
- Execute Mode A deterministic across all 120 scenarios.
- Execute Mode C bounded stress scenarios.
- Start real `inference-serve` on `Qwen3.5-9B-nvfp4.inference`, execute Mode B live scenarios via transparent proxy capture, then tear down cleanly.
- Validate `report.json` against `schemas/report.schema.json` and review `REPORT.md`, `REPORT.html`, `DEFECT_REGISTER.md`, and `WORKLIST.md`.

## Phase 6: Independent Audit & Ship
- Run read-only subagent audit over bridge, harness, scenarios, scoring, and generated evidence (`FINAL_AUDIT.md`).
- Address any harness defects, re-run `./scripts/verify.sh` (all 8 gates) and `pytest evaluation/tests`.
- Commit cleanly on `main` and push to `origin/main`.
