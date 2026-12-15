# Coding Specialist Review — Wave 2 Proposals (Round 1)

- **Reviewer:** `coding-specialist` (`a4f91da2-f562-44a4-b1f6-42e0e5ea7f16`)
- **Timestamp:** 2026-12-15T02:47:48Z
- **Proposals Reviewed:** `wave2-engine-agents-verify.md` (rev 1), `wave2-memory-context-library.md` (rev 1)
- **Verdict:** `VOTE: REJECT` (both proposals)

## Blocking Objections
1. **500-Line Ceiling (`wave2-engine-agents-verify.md` §16):** `client.rs` (484L), `pipeline.rs` (445L), and `turn_runner.rs` (476L) cannot absorb all Wave 2A fixes within 500 lines without §16 authorizing helper splits (`crates/engine/src/sse.rs`, `crates/verify/src/helpers.rs`, delegating combined flow to `verify_runner.rs`/`agent_runner.rs`).
2. **Struct-Literal & API Compatibility (`wave2-engine-agents-verify.md`):**
   - `AgentServices` is constructed by struct literal in tests; keep `AgentServices` unchanged and return `toast_beacons` on `AgentRunResult`.
   - Keep `Beacons{Acknowledge,Snooze,Resolve}Tool::new(beacons)` compatible and add `with_persona(...)`.
   - Keep `VerifyTurnRequest` compatible and add `VerificationPipeline::verify_draft(...)` instead of adding fields to `VerifyTurnRequest`.
   - Preserve `"Revise the draft"` in `messages[0]` and 2-message structure in `revise_draft` for existing mock tests.
3. **`crates/memory/Cargo.toml` (`wave2-memory-context-library.md` §16):** `tokio` is only in `[dev-dependencies]` of `crates/memory/Cargo.toml`, contradicting `write_gate: tokio::sync::Mutex<()>` while §16 forbids editing `Cargo.toml`. Authorize adding `tokio = { workspace = true }` to `crates/memory/Cargo.toml` `[dependencies]` (zero new external crates, DAG-safe).
4. **Rollback Placement (`ISS-019`):** `mark_ingested` runs in `run_ingestion`, not `perform_ingest`; align §6.6 rollback around `mark_ingested` in `run_ingestion`.
5. **Additional Precision:** `recall_for_turn` fallback embedding check when `f.embedding.len() != q_vec.len()`; `ContextAssembler` returning empty prompt when `total_budget <= 4`.
