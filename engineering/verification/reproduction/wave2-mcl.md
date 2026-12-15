# Wave 2B Pre-Fix Reproduction Log (`ISS-014`..`ISS-019`)

- **Baseline Commit:** `ac5ce8a` (`main`, unmodified `crates/*/src/**`)
- **Toolchain:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Date (UTC):** `2026-12-15`

## Summary Matrix

| Issue | Test Binary | Pre-Fix Result |
|---|---|---|
| `ISS-014` | `companion-memory --test repro_wave2_memory` | 2 failed (`list_persona_facts` truncated at `50/60`; 2nd `consolidate_persona` duplicated Knowledge `summarized=1`) |
| `ISS-015` | `companion-memory --test repro_wave2_memory` | 3 failed (`` ```JSON ```` fence parse error; `format_recalled_context` returned `""` on oversized `facts[0]`; `"MÜNCHEN"`/`"münchen"` cosine `0.20`) |
| `ISS-016` | `companion-context --test repro_wave2_context` | 2 failed (13-word bio classified `TemporaryContext, uncertain=false`; `disambiguate_with_dreadnought` omitted `response_format` & failed `` ```JSON ````) |
| `ISS-017` | `companion-context --test repro_wave2_context` | 1 failed (`estimated_tokens=1670 > hard_budget=800` & leaked `MessageStatus::Error`) |
| `ISS-018` | `companion-library --test repro_wave2_library` | 3 failed, 1 passed (`New` re-announced on scan #3; deleted file remained in `list_files`; unreadable subdir aborted `scan_once`; broken symlink skipped via `lstat` on Linux) |
| `ISS-019` | `companion-library --test repro_wave2_library` | 2 failed (Persona B got 0 hits for Persona A library ingest; re-ingest left stale `OLD_UNIQUE_MARKER_111` chunk) |

## Observed Command Runs & Exact Failing Outputs

### 1. `cargo test -p companion-memory --test repro_wave2_memory -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 5 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s`

- `repro_iss014_list_persona_facts_truncates_at_50_when_60_stored` — **FAILED**:
  `panicked at crates/memory/tests/repro_wave2_memory.rs:94:5:`
  `assertion left == right failed: list_persona_facts truncated stored facts (expected 60, got 50)`
  `  left: 50`
  ` right: 60`
- `repro_iss014_consolidate_persona_twice_must_not_duplicate_knowledge_summaries` — **FAILED**:
  `panicked at crates/memory/tests/repro_wave2_memory.rs:183:5:`
  `assertion left == right failed: second consolidate_persona duplicated Knowledge summaries (summarized=1)`
  `  left: 1`
  ` right: 0`
- `repro_iss015_dreadnought_llm_adapter_handles_uppercase_json_fence_and_prose` — **FAILED**:
  `panicked at crates/memory/tests/repro_wave2_memory.rs:208:10:`
  `structured_output must parse uppercase ```JSON fence: Serialization("invalid JSON from Dreadnought: expected value at line 1 column 1")`
- `repro_iss015_format_recalled_context_skips_oversized_first_fact_instead_of_breaking` — **FAILED**:
  `panicked at crates/memory/tests/repro_wave2_memory.rs:261:5:`
  `format_recalled_context broke on oversized facts[0] and dropped smaller facts[1]: formatted=""`
- `repro_iss015_lexical_embedder_handles_unicode_case_and_single_char_tokens` — **FAILED**:
  `panicked at crates/memory/tests/repro_wave2_memory.rs:274:5:`
  `Unicode case mismatch for MÜNCHEN vs münchen: cosine=0.19999999`

### 2. `cargo test -p companion-context --test repro_wave2_context -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s`

- `repro_iss016_classifier_marks_unmatched_12plus_word_biographical_turn_uncertain` — **FAILED**:
  `panicked at crates/context/tests/repro_wave2_context.rs:94:5:`
  `13-word biographical sentence classified as TemporaryContext with uncertain=false (confidence=0.72)`
- `repro_iss016_disambiguate_sends_response_format_and_parses_uppercase_json_fence` — **FAILED**:
  `panicked at crates/context/tests/repro_wave2_context.rs:197:5:`
  `disambiguate_with_dreadnought omitted response_format in ChatRequest: {"messages":[{"role":"system","content":"Classify the user turn into one JSON object {\"category\": \"<name>\", \"confidence\": <0..1>}. Valid categories: long_term_semantic, episodic_memory, relationship_history, temporary_context, active_task_context, always_injected_operational, ephemeral."},{"role":"user","content":"Explain Vulkan swapchains."}],"stream":false,"max_completion_tokens":128,"temperature":0.0}`
- `repro_iss017_context_assembler_enforces_budget_and_skips_error_messages` — **FAILED**:
  `panicked at crates/context/tests/repro_wave2_context.rs:159:5:`
  `ContextAssembler exceeded budget: estimated_tokens=1670 > hard_budget=800`

### 3. `cargo test -p companion-library --test repro_wave2_library -- --nocapture` (`EXIT:101`)
`test result: FAILED. 1 passed; 5 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`

- `repro_iss018_unchanged_new_file_not_reannounced_on_subsequent_scans` — **FAILED**:
  `panicked at crates/library/tests/repro_wave2_library.rs:43:5:`
  `unchanged New file was re-announced on scan #3: ["notes.md"]`
- `repro_iss018_deleted_file_reconciled_from_list_files_after_scan` — **FAILED**:
  `panicked at crates/library/tests/repro_wave2_library.rs:71:5:`
  `deleted file remained in list_files after scan_once: ["ephemeral.md"]`
- `repro_iss018_unreadable_subdir_does_not_abort_scan_of_valid_files` — **FAILED**:
  `panicked at crates/library/tests/repro_wave2_library.rs:126:14:`
  `scan #1 must isolate unreadable dir: Io { path: "/tmp/.tmpEWJENW/library/locked_dir", source: Os { code: 13, kind: PermissionDenied, message: "Permission denied" } }`
- `repro_iss018_broken_symlink_does_not_abort_scan_of_valid_files` — **ok** on Linux (`rustc 1.99.1`):
  `DirEntry::metadata()` invokes `lstat` on Unix, so broken symlinks return `is_symlink() == true, is_file() == false` and are skipped rather than returning `ENOENT`; however `walk_dir` lacks explicit `symlink_metadata()` + canonical visited-dir cycle protection and valid symlinks are silently ignored without logging.
- `repro_iss019_ingested_library_recalled_across_personas` — **FAILED**:
  `panicked at crates/library/tests/repro_wave2_library.rs:164:5:`
  `Persona B received 0 search_library hits for shared library file ingested under Persona A`
- `repro_iss019_reingesting_modified_file_removes_stale_chunks` — **FAILED**:
  `panicked at crates/library/tests/repro_wave2_library.rs:226:5:`
  `re-ingesting modified file left stale duplicate chunk(s) in memory: ["OLD_UNIQUE_MARKER_111 baseline calibration constant alpha.", "NEW_UNIQUE_MARKER_222 revised calibration constant beta with expanded specification prose."]`
