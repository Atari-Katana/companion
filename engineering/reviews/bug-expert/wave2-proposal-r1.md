# Programming Bug Expert Review — Wave 2 Proposals (Round 1)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Timestamp:** 2026-12-15T02:48:18Z
- **Proposals Reviewed:** `wave2-engine-agents-verify.md` (rev 1), `wave2-memory-context-library.md` (rev 1)
- **Verdict:** `VOTE: REJECT`

## Blocking Objections (`wave2-engine-agents-verify.md`)
1. **`ISS-012` (`L78`) Draft Leakage in `tools_enabled && verify_enabled`:** Passing the agent draft inside `app_data_evidence` to `verify_turn` leaks the draft to blind Step 3 `answer_question_blindly` (violating `DRAFT_LEAK_GUARD`), and `verify_turn` runs `step1_draft` ignoring the agent output. Must add `VerificationPipeline::verify_draft(req, draft, ...)` with ONLY schedule/beacons/tool summaries (NEVER `final_text`) in `app_data_evidence`.
2. **`ISS-010` (`L64`) `ReasoningStreamParser` Multi-Chunk Prefilled `</think>`:** `Content` mode drains `pending` eagerly every chunk, so chunk 1 `"internal "` is already emitted as `Content` before chunk 2 `"thought</think>answer"` arrives. Must clarify/handle streaming semantics explicitly (e.g., `new_thinking()` or explicit `seen_tag_transition` bounds + multi-chunk test).
3. **`ISS-013` (`L85`) `AgentServices` Struct-Literal Breakage:** Keep `AgentServices` unchanged and pass internal toast collector via `run_turn` -> `AgentRunResult`.

## Technical Notes (Both Proposals)
1. `ISS-011`: Race error-status `resp.bytes()` against `cancel.cancelled()`; strip empty `"Bearer "` headers in `execute_request`.
2. `ISS-013`: Use non-blocking `try_send` in `TelemetryPermissionHook::finalize_in_flight`.
3. `ISS-012`/`ISS-015`/`ISS-016`: `extract_json_*` brace/bracket scanner must ignore `{`/`}`/`[`/`]` inside JSON string literals.
4. `ISS-014`: Verify `jamjet-engram` `op_reflect` source/metadata fields.
5. `ISS-015`: Validate `!sk.trim().is_empty() && sk.contains(':')` for `metadata["scope_key"]`.
6. `ISS-019`: Roll back `inserted_ids` when `repo.mark_ingested` fails (e.g. `Declined`), and paginate existing `library:{rel_path}#chunk:*` lookup (`> 50` chunks).
7. `ISS-018`: Break PDF loop when `remaining == 0`.
