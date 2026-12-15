# Wave 2 Independent Regression & Differential Verification (`ISS-010`..`ISS-019`)

- **Role:** Independent Verification Engineer (Sections 14 & 15)
- **Baseline Commit:** `ac5ce8a` (`main`, post-Wave 1)
- **Date (UTC):** `2026-12-15`
- **Proposals Audited:**
  - [wave2-engine-agents-verify.md](file:///home/davidjackson/companion/engineering/proposals/wave2-engine-agents-verify.md)
  - [wave2-memory-context-library.md](file:///home/davidjackson/companion/engineering/proposals/wave2-memory-context-library.md)
- **Verdict:** **PASS** (`8/8` `./scripts/verify.sh` gates green; `0` unintended/unknown behavioral deltas; `100%` §16 contract compliance)

---

## 1. Targeted Wave 2 Test Execution (Exact Observed Outputs)

Commands:
```bash
cargo test -p companion-engine -p companion-agents -p companion-verify \
  -p companion-memory -p companion-context -p companion-library -p companion-storage
cargo test -p companion --test e2e_wave2_eav --test e2e_phase3 --test e2e_phase5_agents --test e2e_phase6_beacons
```

Observed Results (`EXIT:0`, total duration `34s`):
- `companion-agents`:
  - `lib`: `0 passed; 0 failed`
  - `tests/acceptance_wave2_agents.rs`: `3 passed; 0 failed` (`2.20s`) — `accept_iss013_sanitize_args_json_redacts_malformed_json`, `accept_iss011_blank_model_override_discovers_and_cancel_aborts_discovery`, `accept_iss013_strict_trimmed_case_insensitive_validation_and_actionable_errors`
  - `tests/agent_tests.rs`: `3 passed; 0 failed` (`0.57s`)
  - `tests/repro_wave2_agents.rs`: `6 passed; 0 failed` (`1.55s`) — `repro_iss011_{build_dreadnought_model_handles_base_url_with_v1_suffix,unconfigured_api_key_omits_fabricated_bearer_auth}`, `repro_iss013_{beacons_resolve_rejects_cross_persona_beacon,tool_error_preserves_actionable_message_for_llm,cancel_mid_tool_finalizes_running_record_in_sqlite,to_rig_history_excludes_error_and_cancelled_messages}`
- `companion-context`:
  - `lib`: `2 passed; 0 failed` (`0.01s`)
  - `tests/repro_wave2_context.rs`: `5 passed; 0 failed` (`0.01s`) — `repro_iss016_{classifier_marks_unmatched_12plus_word_biographical_turn_uncertain,disambiguate_sends_response_format_and_parses_uppercase_json_fence}`, `accept_iss016_personal_preference_with_operational_substring_classifies_semantic`, `repro_iss017_context_assembler_enforces_budget_and_skips_error_messages`, `accept_iss017_small_budget_empty_system_and_oversized_latest_turn_truncation`
- `companion-engine`:
  - `lib`: `2 passed; 0 failed` (`0.00s`)
  - `tests/contract_server.rs`: `3 passed; 0 failed` (`0.08s`)
  - `tests/repro_wave2_engine.rs`: `8 passed; 0 failed` (`0.06s`) — 6 `repro_iss010_*` + `accept_iss010_{new_thinking_multi_chunk_and_split_close_tag,dropped_rx_stops_chat_stream_and_blank_model_omitted}`
- `companion-library`:
  - `lib`: `0 passed; 0 failed`
  - `tests/library_tests.rs`: `2 passed; 0 failed` (`0.05s`)
  - `tests/repro_wave2_library.rs`: `9 passed; 0 failed` (`9.16s` post-amendment) — 4 `repro_iss018_*`, 2 `repro_iss019_*`, `accept_iss018_pdf_corrupt_page_tolerance_and_cumulative_16mib_cap`, `accept_iss018_declined_override_and_new_file_touch_dedup`, `accept_iss019_ingest_failure_and_cancel_rollback_preserve_clean_state`
- `companion-memory`:
  - `lib`: `1 passed; 0 failed` (`0.00s`)
  - `tests/memory_isolation_tests.rs`: `1 passed; 0 failed` (`0.04s`)
  - `tests/repro_wave2_memory.rs`: `6 passed; 0 failed` (`0.06s`) — 2 `repro_iss014_*`, 3 `repro_iss015_*`, `accept_iss015_vector_store_concurrent_upsert_delete_scope_update_and_missing_error`
- `companion-storage`:
  - `lib`: `0 passed; 0 failed`
  - `tests/persistence_tests.rs`: `4 passed; 0 failed` (`0.03s`) — includes `library_mark_ingested_refuses_declined_and_delete_by_rel_path_works`
  - `tests/repro_wave1_tests.rs`: `8 passed; 0 failed` (`0.03s`)
- `companion-verify`:
  - `lib`: `0 passed; 0 failed`
  - `tests/cov_tests.rs`: `1 passed; 0 failed` (`0.02s`)
  - `tests/repro_wave2_verify.rs`: `7 passed; 0 failed` (`0.22s`) — 5 `repro_iss012_*` + `accept_iss012_{verify_draft_string_braces_step6_context_and_empty_guard,step1_empty_content_errors_and_higher_token_cap_used}`
- `companion` (E2E):
  - `tests/e2e_phase3.rs`: `1 passed; 0 failed` (`0.77s`)
  - `tests/e2e_phase5_agents.rs`: `1 passed; 0 failed` (`0.99s`)
  - `tests/e2e_phase6_beacons.rs`: `1 passed; 0 failed` (`1.09s`)
  - `tests/e2e_wave2_eav.rs`: `1 passed; 0 failed` (`0.49s`)

Total across targeted Wave 2 binaries: **75 passed; 0 failed** (including post-amendment `cargo test -p companion-storage -p companion-library && cargo test -p companion --test e2e_phase3`: `24 passed; 0 failed`, `EXIT:0`, `26s`).

---

## 2. Full `./scripts/verify.sh` Verification (8/8 Gates, Post-Revert & Post-Amendment)

1. `[1/8] cargo fmt --all -- --check` — **PASSED**
2. `[2/8] cargo clippy --workspace --all-targets --all-features -- -D warnings` — **PASSED** (`0` warnings)
3. `[3/8] cargo test --workspace --lib` — **PASSED** (`18 passed; 0 failed` across 16 crates)
4. `[4/8] cargo test --workspace --tests` — **PASSED** (`129 passed; 0 failed` across 47 test binaries: 18 lib + 111 integration tests)
5. `[5/8] RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps` — **PASSED**
6. `[6/8] File-size gate (<= 500 lines for .rs, .md, .toml, .sh)` — **PASSED**
7. `[7/8] Placeholder gate (zero stubs/TODO/FIXME in production code)` — **PASSED**
8. `[8/8] cargo build --workspace --all-targets` — **PASSED**

---

## 3. Differential Behavior Verification (`ac5ce8a` vs. Current Working Tree)

| File / Symbol | Observable Behavior Delta | Classification | Issue ID |
|---|---|---|---|
| [client.rs](file:///home/davidjackson/companion/crates/engine/src/client.rs), [sse.rs](file:///home/davidjackson/companion/crates/engine/src/sse.rs), [lib.rs](file:///home/davidjackson/companion/crates/engine/src/lib.rs) | Exports `normalize_root_url` (loops stripping `/` and `/v1`); trims/omits blank `model`; `chat_complete` reads `reasoning_content` or `thinking`; `chat_stream` adds response-header `.timeout(request_timeout_secs.max(5))` & cancelable `parse_http_error`; `sse.rs` uses `Vec<u8>` line buffer, flushes non-`\n` EOF tail, filters `!err.is_null()`, errors on premature EOF without `[DONE]`/`finish_reason`, exits on `tx.closed()`/`send` err, uses `try_send` on cancel | `INTENDED` | `ISS-010` |
| [reasoning_parser.rs](file:///home/davidjackson/companion/crates/engine/src/reasoning_parser.rs) | Adds `new_thinking()` and `seen_tag_transition` guard so pre-tag `</think>` separates prior buffered prefix as `Reasoning` without breaking incomplete `<th` trailing-prefix holds | `INTENDED` | `ISS-010` |
| [subscribers.rs](file:///home/davidjackson/companion/crates/app/src/subscribers.rs) | `EngineHealthProbeSubscriber::timeout` raised from `3s` to `8s`; trims blank model IDs in `on_tick` | `INTENDED` | `ISS-010` |
| [dreadnought_model.rs](file:///home/davidjackson/companion/crates/agents/src/dreadnought_model.rs) | Uses `normalize_root_url`, `Auth::OptionalBearer` with `""` default and strips empty `"Bearer "` headers; trims blank model IDs; adds cancel+deadline around `list_models()`; adds `read_bytes_cancellable` and `stream::unfold` error on cancel in `send`/`send_streaming` | `INTENDED` | `ISS-011` |
| [pipeline.rs](file:///home/davidjackson/companion/crates/verify/src/pipeline.rs), [helpers.rs](file:///home/davidjackson/companion/crates/verify/src/helpers.rs), [lib.rs](file:///home/davidjackson/companion/crates/verify/src/lib.rs) | Adds `VerificationPipeline::verify_draft` (rejecting blank draft at `step1_draft`); `complete_step` sets `response_format: {"type":"json_object"}` when `json_mode`, uses `max(2048)`/`max(512)` token caps, and errors on empty `resp.content`; `parse_questions_json` returns `Ok([])` on `{"questions":[]}` and errors on invalid JSON; `parse_cross_check_json` errors on Step 4 parse failure instead of `0` discrepancies; `build_blind_evidence` reserves `app_data_evidence` + completed `recent_history` before Engram facts; `build_revise_messages` preserves 2-msg `"Revise the draft"` layout with persona/user prompt | `INTENDED` | `ISS-012` |
| [turn_runner.rs](file:///home/davidjackson/companion/crates/app/src/turn_runner.rs), [verify_runner.rs](file:///home/davidjackson/companion/crates/app/src/verify_runner.rs) | Passes `beacons_block + schedule_block` as `app_data_evidence`; when `tools_enabled && verify_enabled`, runs `AgentExecutionService::run_turn`, surfaces UI refreshes/`toast_beacon`, appends `[EXECUTED TOOL EVIDENCE]` (never `final_text`) to `app_data_evidence`, and calls `verify_draft`; runs `spawn_engram_extraction` on `Ok(outcome)`; `finish_error` records `&error` text | `INTENDED` | `ISS-012`, `ISS-013` |
| [hook.rs](file:///home/davidjackson/companion/crates/agents/src/hook.rs), [runner.rs](file:///home/davidjackson/companion/crates/agents/src/runner.rs), [agent_runner.rs](file:///home/davidjackson/companion/crates/app/src/agent_runner.rs), [beacons.rs](file:///home/davidjackson/companion/crates/agents/src/tools/beacons.rs), [engine.rs](file:///home/davidjackson/companion/crates/beacons/src/engine.rs), [calendar.rs](file:///home/davidjackson/companion/crates/agents/src/tools/calendar.rs), [library.rs](file:///home/davidjackson/companion/crates/agents/src/tools/library.rs), [memory.rs](file:///home/davidjackson/companion/crates/agents/src/tools/memory.rs), [tasks.rs](file:///home/davidjackson/companion/crates/agents/src/tools/tasks.rs) | Redacts malformed JSON in `sanitize_args_json`; adds `finalize_in_flight` (`try_send` + SQLite upsert) on cancel/timeout/prompt err; `to_rig_history` filters `MessageStatus::Completed`; replaces `from_error` across all 17 tools with explicit constructors; adds `BeaconService::get_beacon` + `with_persona` cross-persona check on ack/snooze/resolve; propagates `AgentRunResult.toast_beacons` to `emit_beacons_for_persona`; enforces strict trimmed case-insensitive arg validation | `INTENDED` | `ISS-013` |
| [service.rs](file:///home/davidjackson/companion/crates/memory/src/service.rs), [lib.rs](file:///home/davidjackson/companion/crates/memory/src/lib.rs) | Adds paginated `list_scoped_facts_all` (`limit: 200`); adds `consolidate_persona` idempotency guards for `Summarize`/`Reflect`; `format_recalled_context` uses `continue` instead of `break`; adds `library_scope()`, `store_library_chunk`, `recall_library`, `list_library_chunk_ids`, `rollback_fact_ids`; `recall_for_turn` queries persona + library scopes, deduplicates, and re-ranks with cosine similarity | `INTENDED` | `ISS-014`, `ISS-015`, `ISS-019` |
| [Cargo.toml](file:///home/davidjackson/companion/crates/memory/Cargo.toml), [llm_adapter.rs](file:///home/davidjackson/companion/crates/memory/src/llm_adapter.rs), [vector_store.rs](file:///home/davidjackson/companion/crates/memory/src/vector_store.rs), [embedder.rs](file:///home/davidjackson/companion/crates/memory/src/embedder.rs) | Promotes `tokio` to `[dependencies]`; `structured_output` sets `response_format` + balanced fence/prose JSON extraction; `ScopedSqliteVectorStore` serializes `upsert`/`delete`/`delete_by_scope` via `write_gate`, updates `org_id`/`user_id` on conflict, prunes stale partitions, and errors on missing scope; `embed_one` uses Unicode `to_lowercase()`, 1-char tokens, and char 3-grams | `INTENDED` | `ISS-015` |
| [classifier.rs](file:///home/davidjackson/companion/crates/context/src/classifier.rs), [llm_tier.rs](file:///home/davidjackson/companion/crates/context/src/llm_tier.rs) | Checks relationship/semantic markers before operational keywords; unmatched `>= 12`-word fallback yields `0.58` (`uncertain: true`); `disambiguate_with_dreadnought` sets `response_format`, `max_completion_tokens: 256`, robust JSON extraction, and case-insensitive category match | `INTENDED` | `ISS-016` |
| [assembler.rs](file:///home/davidjackson/companion/crates/context/src/assembler.rs) | Removes `.max(512)` floor; returns empty on `total_budget <= 4`; bounds Priority 1–3 cleanly within `sys_text_budget`; omits empty system message; filters `MessageStatus::Completed` and truncates oversized latest turn cleanly | `INTENDED` | `ISS-017` |
| [scanner.rs](file:///home/davidjackson/companion/crates/library/src/scanner.rs), [ingest.rs](file:///home/davidjackson/companion/crates/library/src/ingest.rs), [service.rs](file:///home/davidjackson/companion/crates/library/src/service.rs), [repo_library.rs](file:///home/davidjackson/companion/crates/storage/src/repo_library.rs), [commands.rs](file:///home/davidjackson/companion/crates/app/src/commands.rs) | Skips unchanged `New`/`Failed` and refreshes timestamps without re-announcing `New`/`Failed` on mtime-only `touch` when hash matches; reconciles missing files when subdir walk succeeded; isolates unreadable subdirs, broken symlinks, and symlink cycles via `symlink_metadata` + `canonicalize`; `ingest_file` acquires `op_lock`; `mark_ingested` enforces `status != 'declined'` while `mark_ingested_with_override` supports explicit `allow_declined_override`; adds `delete_by_rel_path`; sets `cancellable: true`; cumulative 16 MiB + page-tolerant PDF extraction; atomic chunk replace + rollback; spawns `IngestLibraryFile` asynchronously | `INTENDED` | `ISS-018`, `ISS-019` |

`UNINTENDED`: **0** | `UNKNOWN`: **0**.

---

## 4. §16 Contract Compliance Check

- **Permitted vs. Prohibited Paths:** `git diff ac5ce8a -- crates/ui crates/core crates/persona crates/emotion crates/heartbeat crates/progress Cargo.toml migrations` is completely empty. `crates/memory/Cargo.toml` promoted `tokio = { workspace = true }` from `[dev-dependencies]` to `[dependencies]` (no new external crates; root `Cargo.toml` untouched). New source modules `crates/engine/src/sse.rs` (`262` lines) and `crates/verify/src/helpers.rs` (`265` lines) keep `client.rs` (`356`) and `pipeline.rs` (`388`) `<= 500` lines. Note: [persistence_tests.rs](file:///home/davidjackson/companion/crates/storage/tests/persistence_tests.rs) received an additive test covering the permitted [repo_library.rs](file:///home/davidjackson/companion/crates/storage/src/repo_library.rs) changes.
- **Preserved Interfaces:** `AgentServices` and `VerifyTurnRequest` retain identical fields. `DreadnoughtClient`, `VerificationPipeline::{new, verify_turn}`, `Beacons{Acknowledge,Snooze,Resolve,Create}Tool::new`, `EngramMemoryService`, `ContextAssembler`, `PersistenceClassifier`, `LibraryService::search_library`, and `LibraryRepository` preserve full backward compatibility.
- **File Size Limits (`<= 500` lines):** Verified via Gate 6 and `wc -l`; largest Wave 2 files are `crates/agents/src/tools/beacons.rs` (`496` lines) and `crates/app/src/turn_runner.rs` (`483` lines).
