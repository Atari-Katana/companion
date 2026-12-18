# Companion — Ten-Discipline Independent Specification Certification (`8960a80`)

- **Target Specification:** `MASTER_DESIGN_SPECIFICATION.md`, `docs/spec/part2-services-ui-persistence.md`, `docs/spec/part3-eval-rebuild-governance.md`
- **Reference Commit:** `8960a8039f6535ef8460fb6dfc9359986e06ab3a` (`main`)
- **Review Date:** 2026-12-18
- **Overall Certification Status:** **`APPROVE WITH RESERVATIONS`** (10/10 independent read-only disciplines completed; all Spec-vs-Code factual inaccuracies reconciled into the specification; open Code-vs-Spec engineering items tracked in [FINDINGS_REGISTER.md](FINDINGS_REGISTER.md)).

| # | Discipline | Subagent ID | Scope Audited | Verdict | High / Med Spec-vs-Code | High / Med Code-vs-Spec |
|---|---|---|---|---|---:|---:|
| 1 | System Architecture & Dependency Boundaries | `e9d46943-c803-42e3-a4bd-7af625e516d0` | `Cargo.toml`, `Cargo.lock`, all 18 crates, §§2, 2.1.1, 2.2, 2.3, 24 | `APPROVE WITH RESERVATIONS` | 1 H, 1 M | 1 H, 1 M |
| 2 | Rust Implementation & API Contracts | `02af7a49-1f5f-402f-a4a4-f4288053096d` | `crates/core`, `crates/engine`, `crates/app/src/tts.rs`, §§4, 5, 19 | `APPROVE WITH RESERVATIONS` | 0 H, 2 M | 2 H, 2 M |
| 3 | Persistence & Migration Integrity | `9d2c0315-4744-40c5-ab07-35ca630995f8` | `crates/storage/migrations/001..008*.sql`, `crates/storage/src/`, §§2.3, 20 | `APPROVE WITH RESERVATIONS` | 0 H, 1 M | 0 H, 2 M |
| 4 | Conversation Lifecycle & Concurrency | `cec6f20c-f585-408d-88c0-f32c0ad707f1` | `crates/app/src/`, `crates/heartbeat`, `crates/progress`, §§3, 6, 16 | `APPROVE WITH RESERVATIONS` | 0 H, 1 M | 1 H, 4 M |
| 5 | Memory Extraction & Retrieval | `0c9d44e8-4ea9-404b-9fd1-ff63edafab67` | `crates/memory/src/`, `crates/context/src/`, §§5.2, 7.1, 7.3, 7.5, 7.7, 8 | `APPROVE WITH RESERVATIONS` | 0 H, 0 M | 0 H, 2 M |
| 6 | Epistemic Provenance & Temporal Correctness | `44f1c125-64d4-43a2-b958-fb89f83f69a1` | `crates/core/src/epistemic*`, `crates/memory/src/{epistemic,temporal*,consolidation*}`, `crates/storage/src/repo_mgi*`, §§7.2, 7.4, 7.6, 20.3 | `APPROVE WITH RESERVATIONS` | 0 H, 1 M | 3 H, 2 M |
| 7 | Chain of Verification | `3f04eb1d-f92f-45d0-ac21-3c03fde0e6bf` | `crates/core/src/verify.rs`, `crates/verify/src/`, `verify_runner.rs`, `repo_verify.rs`, `verify_panel.rs`, §9 | `APPROVE WITH RESERVATIONS` | 1 H, 0 M | 1 H, 4 M |
| 8 | Persona & Affective Behavior | `1ecaba11-a636-412a-97ea-59a3b8e7653c` | `docs/personas/clara-pennington-v3.md`, `crates/persona`, `crates/emotion`, `emotion_appraisal.rs`, §§10, 11 | `APPROVE WITH RESERVATIONS` | 0 H, 2 M | 0 H, 0 M |
| 9 | Agent/Tool Security & Operational Services | `c1c06a4f-f67a-4e53-88be-fa5ac8680f7c` | `crates/{agents,library,calendar,signals,ui}/src/`, §§12–15, 18, 21 | `APPROVE WITH RESERVATIONS` | 1 H, 2 M | 1 H, 3 M |
| 10 | Evaluation, Reliability & Release Engineering | `0f1e4be3-8398-413f-bb10-9cf3ea926c1b` | `crates/{eval_bridge,autotune}`, `evaluation/`, `scripts/verify.sh`, Appendix A, §§22–28 | `APPROVE WITH RESERVATIONS` | 1 H, 1 M | 0 H, 0 M |

## Core Contracts Verified Across `8960a80`
- **Build & Workspace DAG:** 18 crates, Rust Edition 2024 (`1.99.1`), zero dependency cycles, zero `#![forbid(unsafe_code)]` violations, `storage` isolated to `core` only, `ui` free of `sqlx`/`reqwest`, and release `app`/`engine` free of Python or `eval_bridge`.
- **Transport & Stream Safety:** Port `1234` default + `DREADNOUGHT_URL`, blank-key header omission, `/v1/v1` normalization, 4 MiB SSE cap, UTF-8/CRLF split framing, `<think>` separation, tools off by default, and stream cancellation.
- **Persistence & MGI Invariants:** Migrations `001..008`, WAL/`foreign_keys`/`NORMAL`/`busy_timeout >= 500ms`/`integrity_check`, cascade-safe UPSERTs, pure-Rust `bge-small-en-v1.5`, dual-partition `ScopedSqliteVectorStore`, safe FTS5, single-TX `write_gate` commit-then-publish, epistemic ceilings & authority tiers, blind CoV Step 3 draft-leak & `is_step3_authoritative` guards.
- **Persona & Operational Subsystems:** Clara Pennington v3.0 wired into `ensure_default_persona()` with 512/8K context headroom, monotonic `affect_epoch`, bit-identical `atrium-emotion` RNG snapshot/restore, `EmotionShift` signal exclusion, `MemoryStoreTool` quarantine, declined library lock/guard, 16 MiB PDF decompression cap, RRULE/DST/DAG cycles, Signals scopes/Quiet Hours, 5 typography roles + font validation fallback, and 152 YAML eval scenarios (`120` base + `32` MGI, 46/46 Appendix A paths verified present).

## Reconciliation Summary
All identified **Spec-vs-Code inaccuracies** were corrected directly in `MASTER_DESIGN_SPECIFICATION.md`, `docs/spec/part2-services-ui-persistence.md`, and `docs/spec/part3-eval-rebuild-governance.md` per Appendix B's Source-Grounding Rule. Open **Code-vs-Spec gaps** remain explicitly logged in [FINDINGS_REGISTER.md](FINDINGS_REGISTER.md).

## High-Severity Remediation Addendum
All **8 High-severity Code-vs-Spec findings** (`SPEC-H02`, `SPEC-H03`, `SPEC-H04`, `SPEC-H05`, `SPEC-H06`, `SPEC-H07`, `SPEC-H08`, `SPEC-H11`) have been remediated in Rust with dedicated regression tests and synced into the specification and [FINDINGS_REGISTER.md](FINDINGS_REGISTER.md) (`REMEDIATED_AND_VERIFIED`); remaining Medium/Low items remain honestly tracked as `OPEN_CODE_GAP`.
