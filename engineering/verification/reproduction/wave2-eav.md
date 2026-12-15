# Wave 2A Pre-Fix Reproduction Log (`ISS-010`..`ISS-013`)

- **Baseline Commit:** `ac5ce8a` (`main`, unmodified `crates/*/src/**`)
- **Toolchain:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Date (UTC):** `2026-12-15`

## Summary Matrix

| Issue | Test Binary | Pre-Fix Result |
|---|---|---|
| `ISS-010` | `companion-engine --test repro_wave2_engine` | 6 failed (UTF-8 split U+FFFD, premature EOF `Finished`, `"error": null`, prefilled `</think>`, `message.thinking`, `/v1/v1`) |
| `ISS-011` | `companion-agents --test repro_wave2_agents` | 2 failed (`/v1/v1/chat/completions` 404, fabricated `Bearer dreadnought-local`) |
| `ISS-012` | `companion-verify --test repro_wave2_verify` | 5 failed (fenced JSON & prose non-JSON collapse to 0 discrepancies, `response_format` ignored, empty `questions:[]` fallback, Step 3 `app_data_evidence` starvation) |
| `ISS-013` | `companion-agents --test repro_wave2_agents` | 4 failed (cross-persona `beacons_resolve`, `"the tool failed"` redaction, cancel leaves `Running` in SQLite, `to_rig_history` includes `Error`/`Cancelled`/`Streaming`) |

## Observed Command Runs & Exact Failing Outputs

### 1. `cargo test -p companion-engine --test repro_wave2_engine -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 6 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`

- `repro_iss010_split_utf8_emoji_across_sse_chunks_corrupts` — **FAILED**:
  `panicked at crates/engine/tests/repro_wave2_engine.rs:87:5: split UTF-8 emoji corrupted to replacement char: "\u{FFFD}\u{FFFD}\u{FFFD}"`
- `repro_iss010_premature_tcp_eof_without_done_or_finish_reason_errors` — **FAILED**:
  `panicked at crates/engine/tests/repro_wave2_engine.rs:117:5: premature EOF must error instead of emitting StreamEvent::Finished (saw_error=false, saw_finished=true)`
- `repro_iss010_null_error_field_in_sse_chunk_does_not_abort` — **FAILED**:
  `panicked at crates/engine/tests/repro_wave2_engine.rs:140:20: error: null must not abort SSE stream: ServerError { status: 500, message: "unknown stream error" }`
- `repro_iss010_prefilled_close_think_without_open_tag_separates_reasoning` — **FAILED**:
  `panicked at crates/engine/tests/repro_wave2_engine.rs:169:5: assertion left == right failed: left: "" right: "internal thought"`
- `repro_iss010_chat_complete_preserves_message_thinking_field` — **FAILED**:
  `panicked at crates/engine/tests/repro_wave2_engine.rs:209:5: assertion left == right failed: left: None right: Some("deep step")`
- `repro_iss010_normalize_root_strips_repeated_v1_suffixes` — **FAILED**:
  `panicked at crates/engine/tests/repro_wave2_engine.rs:238:5: assertion left == right failed: base_url with /v1/v1 left /v1 suffix and failed /health: EngineHealthReport { state: Unavailable, latency_ms: Some(1), error_summary: Some("HTTP 404") }`

### 2. `cargo test -p companion-agents --test repro_wave2_agents -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 6 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.16s`

- `repro_iss011_build_dreadnought_model_handles_base_url_with_v1_suffix` — **FAILED**:
  `panicked at crates/agents/tests/repro_wave2_agents.rs:265:5: base_url ending in /v1 must not hit /v1/v1/chat/completions 404: Err(Prompt(Report(ErrorReport { kind: ProviderResponse, retryable: false, message: "ProviderResponseError: status 404 Not Found: ", code: None, http_status: Some(404), ... })))`
- `repro_iss011_unconfigured_api_key_omits_fabricated_bearer_auth` — **FAILED**:
  `panicked at crates/agents/tests/repro_wave2_agents.rs:279:5: unconfigured api_key must not send fabricated Authorization header: [Some("Bearer dreadnought-local")]`
- `repro_iss013_beacons_resolve_rejects_cross_persona_beacon` — **FAILED**:
  `panicked at crates/agents/tests/repro_wave2_agents.rs:314:5: assertion left != right failed: Persona A must not resolve Persona B's private beacon (left: Completed, right: Completed)`
- `repro_iss013_tool_error_preserves_actionable_message_for_llm` — **FAILED**:
  `panicked at crates/agents/tests/repro_wave2_agents.rs:343:5: assertion left != right failed: LLM received generic redacted error instead of actionable error (left: "the tool failed", right: "the tool failed")`
- `repro_iss013_cancel_mid_tool_finalizes_running_record_in_sqlite` — **FAILED**:
  `panicked at crates/agents/tests/repro_wave2_agents.rs:430:5: cancelling mid-tool left ToolExecutionStatus::Running in SQLite: [ToolExecutionRecord { ..., tool_name: "library_ingest_deferred", ..., status: Running, ... }]`
- `repro_iss013_to_rig_history_excludes_error_and_cancelled_messages` — **FAILED**:
  `panicked at crates/agents/tests/repro_wave2_agents.rs:473:5: assertion left == right failed: to_rig_history included non-completed messages (left: 5, right: 2)`

### 3. `cargo test -p companion-verify --test repro_wave2_verify -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 5 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`

- `repro_iss012_step4_fenced_json_must_not_silently_emit_zero_discrepancies` — **FAILED**:
  `panicked at crates/verify/tests/repro_wave2_verify.rs:129:5: fenced JSON in Step 4 silently collapsed to was_revised=false, discrepancies=0`
- `repro_iss012_step4_prose_non_json_must_not_emit_unrevised_hallucinated_draft` — **FAILED**:
  `panicked at crates/verify/tests/repro_wave2_verify.rs:154:5: non-JSON prose in Step 4 silently returned Ok with unrevised hallucinated draft: Ok((false, 0, "HALLUCINATED DRAFT: Dreadnought serves on port 9999."))`
- `repro_iss012_complete_step_sends_response_format_when_json_mode_true` — **FAILED**:
  `panicked at crates/verify/tests/repro_wave2_verify.rs:185:5: complete_step ignored json_mode (step2 response_format=None, step4=None)`
- `repro_iss012_plan_questions_empty_array_skips_blind_fallback` — **FAILED**:
  `panicked at crates/verify/tests/repro_wave2_verify.rs:209:5: empty {"questions":[]} triggered blind fallback question: [VerificationQa { question: "Verify all specific factual claims in the draft.", ... }]`
- `repro_iss012_step3_reserves_slot_for_app_data_evidence_when_engram_full` — **FAILED**:
  `panicked at crates/verify/tests/repro_wave2_verify.rs:263:5: app_data_evidence was starved by Engram facts in Step 3` (5 `[engram:note:*]` facts filled `cap=5`, omitting `[app:operational_state]`).
