# Final Audit Report — Companion System Capability Evaluation

## 1. Independent Audit Verdict
- **Audit Scope:** Production isolation (`git status`, `git diff`), `crates/eval_bridge/`, `evaluation/companion_eval/`, `evaluation/scenarios/` (120 scenarios), Modes A/B/C outputs, and `scripts/verify.sh` repository gates.
- **Verdict:** **PASS (post-audit fixes verified)**. Zero production crates modified (`git diff crates/` empty); zero placeholder or `unsafe` code; all 5 concrete harness/scenario audit findings resolved and re-verified (`pytest`: 6/6 PASS; targeted scenarios `COVE-001` 5/5 PASS, `COVE-003` 3/3 PASS, `INT-003` 2/2 PASS, `CTX-013` 4/7 PASS).

## 2. Execution Summary Across Modes A, B, and C
| Mode | Run ID | Inference Backend / Model | Scenarios Executed | Assertions (P / F / Part / Skip) | Duration |
|---|---|---|---:|---:|---:|
| **Mode A (Deterministic)** | `20261216T063815Z_deterministic` | `mock-dreadnought-http` / `mock-dreadnought-qwen3.5` | `120 / 120` | `214 / 13 / 0 / 0` (`100.0%` cov) | `170.39s` |
| **Mode C (Stress)** | `20261216T064115Z_stress` | `mock-dreadnought-http` / `mock-dreadnought-qwen3.5` | `10 / 120` | `22 / 0 / 0 / 205` (`9.7%` cov) | `22.47s` |
| **Mode B (Live)** | `20261216T064344Z_live` | `live-dreadnought (127.0.0.1:13379)` / `Qwen3.5-9B-nvfp4` | `29 / 120` | `60 / 11 / 1 / 155` (`31.7%` cov) | `147.65s` |

### Mode A Capability Scores (`20261216T063815Z_deterministic`)
- **CoVe (`cove`):** `100.0%` (`STRONG`, `39/39`) — Draft isolation, claim decomposition, blind QA, and discrepancy revision work cleanly in deterministic pipeline flows.
- **Cross-System Integration (`integration`):** `100.0%` (`STRONG`, `34/34`) — End-to-end persistence, cancellation-vs-new-turn isolation, and multi-conversation stress flows pass.
- **Conversation (`conversation`):** `97.6%` (`STRONG`, `61/61`) — Streaming, turn lifecycle ownership, cancellation, and conversation isolation work (`CONV-009` fails on empty SSE completion).
- **Memory (`memory`):** `92.5%` (`STRONG`, `41/41`) — Direct store, restart survival, namespace isolation, and deletion hold (`MEM-003`, `MEM-006`, `MEM-018` fail).
- **Emotional (`emotional`):** `89.7%` (`PARTIAL`, `27/27`) — Core PAD appraisal and persistence hold (`EMO-006`, `EMO-007`, `EMO-016` fail).
- **Context (`context`):** `87.5%` (`CRITICAL FAILURE`, `25/25`, `1` critical failure) — Priority ordering and window clamping work (`CTX-005`, `CTX-013`, `CTX-014` fail).

## 3. Confirmed Companion Defects & Prioritized Remediation Worklist
1. **`WORK-001 [P1 / HIGH]` (`MEM-006` — Confirmed in BOTH Mode A & Live Mode B):** Updating `"two passenger platforms"` -> `"three passenger platforms"` stores both facts concurrently in Engram without invalidating or superseding the stale fact (`crates/memory/src/service.rs`).
2. **`WORK-002 [P3 / HIGH+MEDIUM]` (`MEM-003`, `MEM-018` — Tier-1 Extraction Gating):** `PersistenceClassifier` Tier-1 heuristics set `should_extract=false` on declarative domain statements (`"The town of Sommerfeld..."`) and explicit permanent constraints (`"Always remember my permanent constraint..."`), blocking Engram extraction whenever classification gating suppresses LLM extraction.
3. **`WORK-003 [P4 / CRITICAL]` (`CTX-005` — Cancelled/Error User Turns in Prompt History):** `crates/context/src/history.rs:134` excludes cancelled assistant replies, but user prompts (`FAIL_TURN`, `CANCEL_TURN`) inserted as `MessageStatus::Completed` (`crates/app/src/turn_runner.rs:52`) remain in assembled prompt history.
4. **`WORK-004 [P4 / MEDIUM]` (`CTX-013`, `CTX-014` — Classifier & Eviction Gap):** `PersistenceClassifier` Tier-1 heuristics route `active_task_context`, `always_injected_operational`, and `ephemeral` test prompts to `temporary_context` (`CTX-013` re-verified post-audit at `4/7` PASS, `3/7` FAIL), and `ContextAssembler` drops evicted older turns without inline summarization when Engram has not extracted them (`4821` lost in `CTX-014`).
5. **`WORK-005 [P6 / HIGH]` (`EMO-016`, `EMO-006`, `EMO-007` — Emotional Consistency & Lexicon):** `turn_runner.rs:82-87` mutates PAD affect (`-0.439` Pleasure, `"Disgust"`) on a cancelled turn before checking cancellation; lexicon (`crates/emotion/src/mapper.rs`) lacks `relief`/`phew` and `grief`/`lost`/`bereavement`, leaving PAD at `[0, 0, 0]` Neutral.
6. **`WORK-006 [P8 / HIGH]` (`CONV-009` — Empty Completion Classification):** `turn_runner.rs:451-456` only treats empty content as an error/recovery case when reasoning is non-empty; zero-token empty SSE completions finalize as `StreamFinished` + `MessageStatus::Completed`.

## 4. Mode B Live Observations & Audit Remediation
- **Real Live Behavior (`Qwen3.5-9B-nvfp4`):** Confirmed `MEM-006` supersession failure live. Exposed live async timing where `MEM-002` passed `context_classify` (`long_term_semantic`, `confidence=0.95`) but hit its `1500ms` wait before sequential `emotion_appraisal` + `engram_extract` HTTP calls finished; exposed `COVE-001/003` & `INT-003` answering accurately on Pass 1 from recalled memory (`was_revised=False`), `CONV-016` emitting direct answers without `<think>` blocks, `CONV-002` natural anaphora (`Alice leads the project...`) omitting `"Copperfield"`, and `COVE-013` qualifying `"the secret tunnel"` outside literal keyword tokens.
- **Post-Audit Fixes Applied & Verified:**
  - `evaluation/companion_eval/exec_checks.py`: closed silent empty-report bypass in `_check_verify_report` when expectations (`was_revised`, etc.) are set; guarded `None` operands in `_check_var_condition`.
  - `evaluation/companion_eval/reporting.py` & `runner.py`: emitted active `--mode {mode}` in reproduction commands.
  - `evaluation/companion_eval/mock_dreadnought.py`: recorded client-aborted proxy requests in `finally` without `BrokenPipeError` stderr noise.
  - `evaluation/companion_eval/persistence.py`: added `"x-api-key"` redaction.
  - `evaluation/scenarios/context/CTX-013.yaml`: expanded assertions to cover all 7 taxonomy categories.
