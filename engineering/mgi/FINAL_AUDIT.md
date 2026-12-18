# Companion MGI — Independent Adversarial Audit (Agent 12)

- **Auditor:** Agent 12 (`dce86539-3541-40db-8549-511a505b34f2`, independent `research` subagent excluded from authoring edits)
- **Initial Audit Verdict:** `REJECT` (5 Critical, 5 High, 4 Medium findings)
- **Final Re-Audit Verdict:** **`APPROVE`** (0 Critical, 0 High, 0 Medium remaining; 6 non-blocking Low residual observations)

## 1. Remediated Critical, High & Medium Findings

| ID | Severity | Status | Fix Location & Verification |
|---|---|---|---|
| **C1** | Critical | RESOLVED | `crates/memory/src/consolidation.rs:203-204` (`from_fact_id: None, to_fact_id: Some(fact.id)`); test `explicit_conversation_fact_with_high_access_promotes_without_check_crash`. |
| **C2** | Critical | RESOLVED | `crates/verify/src/{memory_grounding.rs:65-96,helpers.rs:167-176}`, `crates/app/src/turn_runner.rs:318-325` (`is_step3_authoritative`, current prompt & aborted-turn removal, `executors.py:114-126` fixture alignment); test `step3_filters_unverified_tool_claims_and_maps_discrepancies_per_question`. |
| **C3** | Critical | RESOLVED | `crates/verify/src/memory_grounding.rs:137-273,290-333` (`find_matching_discrepancy` overlap `> 0`, `used_discs` tracking, unmatched discrepancy verdicts, strict historical check). |
| **C4** | Critical | RESOLVED | `crates/memory/src/epistemic.rs:96-100,183-203,324-327,363` (retain short digits, imperative prefixes, block assistant-only digits/proper nouns & multi-clause hypothetical leaks); test `assistant_injected_digit_and_multiclause_hypothetical_are_blocked`. |
| **C5** | Critical | RESOLVED | `crates/memory/src/{extraction.rs:337-358,temporal_store.rs:92-100,consolidation.rs:99-101,144-151,consolidation_synth.rs:64-88,179-197}`, `crates/agents/src/tools/memory.rs:171-182` (`may_promote_to_knowledge()`, `MemoryStoreTool` quarantine, non-compounding decay & `0.50` legacy cap, no upward clamp). |
| **H1** | High | RESOLVED | `crates/storage/src/repo_verify.rs:60-128,195-233` (persists `epistemic_verdict`, counts, and `verification_claim_links` in single TX); test `verify_repo_persists_epistemic_verdict_counts_and_claim_links`. |
| **H2** | High | RESOLVED | `crates/context/src/{evidence_format.rs:226,279-304,assembler.rs:150-152}` (`neutralize_control_tokens`, non-destructive `packed_rev` simulation, `filtered_history` budget reserve); test `evicted_excerpt_neutralizes_control_tokens_and_empty_recall_clears_memory_prose`. |
| **H3** | High | RESOLVED | `crates/context/src/assembler.rs:240-246`, `crates/signals/src/engine.rs:277,293-297,483-486`, `crates/storage/src/repo_signals.rs:315` (clears `"reflective of shared past context"` on empty recall; bars `EmotionShift` injection). |
| **H4** | High | RESOLVED | `crates/memory/src/{consolidation_synth.rs:253-341,service_mgi.rs:234-358,426-459,vector_store.rs:176-184}` (single SQLite TX + `write_gate` before RAM partition mutations). |
| **H5** | High | RESOLVED | `crates/verify/src/pipeline.rs:202-206` (`SkippedNoClaims`), `crates/context/src/evidence_format.rs:43-64,93-117` (`[VERIFIED LIBRARY REFERENCES]` & readable conflicts), plus MGI doc symbol alignment. |
| **M1** | Medium | RESOLVED | `crates/memory/src/retrieval.rs:117,124,305,328-341` (`has_historical_facts` + `cosine_with_stored`, removed dead fallback). |
| **M2** | Medium | RESOLVED | `crates/storage/src/repo_mgi.rs:249-278` (enforced `scope_key = ?2` on evidence-link queries). |
| **M3** | Medium | RESOLVED | `crates/memory/src/temporal.rs:187-190,233-265` (general `descriptor_drift` replacing domain-specific slot nouns). |
| **M4+** | Medium | RESOLVED | `crates/memory/src/service.rs:164-214` (replaced `self.memory.recall` in `recall_library`), exposing & fixing `crates/library/src/ingest.rs:213-223` 16 MiB PDF `MemoryLimitExceeded` break (`repro_wave2_library` 9/9 PASS). |

## 2. Non-Blocking Low Residual Observations (Documented for Future Work)

1. `crates/verify/src/memory_grounding.rs:122,169`: `.contains(" | HISTORICAL / SUPERSEDED]")` misses a historical snippet carrying an open `| CONFLICT` suffix (mitigated by `historical:` prefix check at line 322).
2. `crates/verify/src/memory_grounding.rs:158-164`: `has_authoritative_evidence` omits `conversation:user` (fails safe by flagging unextracted chat turns rather than falsely confirming).
3. `crates/memory/src/consolidation.rs:61-72,151` & `consolidation_synth.rs:76-80`: Summarizing a mixed chunk with a `Hypothetical` item preserves `HypotheticalSpeculative` authority and `<= 0.3825` confidence while labeling `derived_status` `Inferred`; decay floor `.clamp(0.05, ...)` can lift `base_confidence < 0.05` up to `0.05`.
4. `crates/memory/src/service.rs:203-211`: `recall_library` scans scoped `Knowledge` facts before intersecting with `by_id` (optimize to targeted `by_id` fetch for very large libraries).
5. `crates/agents/src/tools/memory.rs:115`: Schema help text still prints `(default: knowledge)` while line 172 enforces `MemoryTier::Conversation`.
6. MGI documentation alignment resolved in Wave 3/Phase 9 doc pass.
