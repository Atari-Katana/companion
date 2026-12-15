# Wave 2B Proposal & Implementation Contract: Memory, Context & Library (`ISS-014`..`ISS-019`)

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-014` | W2B | HIGH | P1 | CONFIRMED | `memory` (`service.rs`) |
| `ISS-015` | W2B | HIGH | P1 | CONFIRMED | `memory` (`llm_adapter.rs`, `vector_store.rs`, `embedder.rs`, `service.rs`) |
| `ISS-016` | W2B | HIGH | P1 | CONFIRMED | `context` (`classifier.rs`, `llm_tier.rs`) |
| `ISS-017` | W2B | HIGH | P1 | CONFIRMED | `context` (`assembler.rs`) |
| `ISS-018` | W2B | HIGH | P1 | CONFIRMED | `library` (`scanner.rs`, `ingest.rs`, `service.rs`), `storage`, `app` |
| `ISS-019` | W2B | CRIT | P0 | CONFIRMED | `library` (`ingest.rs`, `service.rs`), `memory` (`service.rs`) |

Pre-fix reproduction log: [wave2-mcl.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave2-mcl.md).

## 2. Executive Summary & Scope
Resolves six correctness, budget-enforcement, filesystem-scanner, and memory-isolation/library-sharing defects across `companion-memory`, `companion-context`, `companion-library`, `companion-storage`, and `crates/app` (`commands.rs`) while preserving the 16-crate unidirectional dependency DAG (`docs/architecture.md`) and keeping all files `<= 500` lines.

## 3. Root Cause Analysis (RCA)
- **`ISS-014` (`crates/memory/src/service.rs`)**:
  1. `list_persona_facts` (`L212-218`) uses `FactFilter::new().with_scope(...)`, whose `jamjet-engram` default is `limit: 50, offset: 0`, silently truncating counts/lists when a persona has `> 50` facts.
  2. `consolidate_persona` (`L189-209`) delegates unconditionally to `self.memory.consolidate(...)` with `summarize_threshold: 25` on the 5-minute `MemoryConsolidationSubscriber` cadence. `engram`'s `op_summarize` lists all `Conversation` facts (including rows already tagged `metadata["summarized"] = true`) and inserts new `Knowledge` summaries whenever `>= 25` exist, creating duplicate Knowledge spam every 5 minutes (and `op_reflect` similarly repeats once Knowledge facts `>= 10`).
- **`ISS-015` (`crates/memory/src/{llm_adapter.rs,vector_store.rs,service.rs,embedder.rs}`)**:
  1. `DreadnoughtLlmAdapter::structured_output` (`llm_adapter.rs:54-84`) omits `response_format: Some({"type":"json_object"})`, and `strip_markdown_json_fence` (`L87-96`) only strips lowercase ```` ```json ```` / leading ```` ``` ````, failing on ```` ```JSON ```` fences or prose-wrapped JSON.
  2. `ScopedSqliteVectorStore::upsert` (`vector_store.rs:158-213`) updates SQLite and `partitions` without serializing concurrent `upsert`/`delete` mutations (race between `upsert` and `delete`), omits `org_id`/`user_id` from `ON CONFLICT(fact_id) DO UPDATE`, does not prune an old partition bucket if a `fact_id` moves scopes, and falls back to `"default:"` in `resolve_scope_for_fact` (`L104-110`) instead of returning an error.
  3. `format_recalled_context` (`service.rs:118-120`) executes `break` when `used + cost > token_budget`, dropping all smaller subsequent facts if `facts[0]` is oversized.
  4. `DeterministicLexicalEmbedder::embed_one` (`embedder.rs:35-55`) calls `to_ascii_lowercase()` (leaving `"Ü"` in `"MÜNCHEN"` uppercase), drops 1-char tokens like `"C"` via `filter(|t| t.len() >= 2)`, and slices character trigrams over raw UTF-8 `.as_bytes().windows(3)` instead of Unicode `char` windows.
- **`ISS-016` (`crates/context/src/{classifier.rs,llm_tier.rs}`)**:
  1. `classify_rules` (`classifier.rs:124-234`) evaluates broad operational substrings (`"quiet hours"`, `"focus mode"`) before personal/semantic indicators (`"i prefer"`, `"my name is"`), and assigns unmatched `>= 12`-word turns `TemporaryContext` with `confidence: 0.72` (`uncertain: false`), bypassing Tier-2 disambiguation on substantive biographical statements.
  2. `disambiguate_with_dreadnought` (`llm_tier.rs:36-74`) omits `response_format`, caps output at `128` tokens, only strips lowercase ```` ```json ```` fences, and performs case-sensitive category matching.
- **`ISS-017` (`crates/context/src/assembler.rs`)**:
  `ContextAssembler::assemble` (`L86-168`) forces `.max(512)` on `total_budget` (breaking small configured budgets), adds Priority 1–3 system sections without enforcing `total_budget` or subtracting Priority 1 before packing history, always appends `packed_rev` when empty even if the latest message exceeds `remaining_history_budget`, emits an empty `"system"` message when `sys_content` is empty, and never filters `MessageStatus::{Error,Cancelled,Streaming}` from `inputs.history`.
- **`ISS-018` (`crates/library/src/{scanner.rs,ingest.rs,service.rs}`, `crates/storage/src/repo_library.rs`, `crates/app/src/commands.rs`)**:
  1. `LibraryScanner::scan_once` (`scanner.rs:83-202`) only skips `Declined`, future `Deferred`, and unchanged `Ingested` files; unchanged `New` files re-hash and re-emit `LibraryFilesDetected` on every 10s scan tick indefinitely, and unchanged `Failed` files re-hash (and re-announce if `content_hash` is `None`). Deleted files are never reconciled from `library_files` or `stability`.
  2. `walk_dir` (`scanner.rs:251-307`) uses `entry.metadata()` without canonical cycle tracking and propagates per-subdir/per-entry errors with `?`, aborting the whole scan on an unreadable subdir.
  3. `LibraryService::ingest_file` (`service.rs:116-132`) does not acquire `self.op_lock`, leaving a race with `scan_once`/`decline_file`; `mark_ingested` (`repo_library.rs:198-223`) lacks `AND status != 'declined'`; `run_ingestion` (`ingest.rs:48`) passes `cancellable: false`; `commands.rs:202-214` awaits `ingest_file` inline on the command loop, stalling UI commands; `extract_text_from_file` (`ingest.rs:172-183`) applies `MAX_PDF_DECOMPRESSED_BYTES` (16 MiB) per page instead of cumulatively and aborts the whole PDF on any single bad page.
- **`ISS-019` (`crates/library/src/{ingest.rs,service.rs}`, `crates/memory/src/service.rs`)**:
  1. `perform_ingest` (`ingest.rs:128-136`) stores library chunks inside the active `persona_id` scope instead of a shared global library scope, so other personas receive `0` hits via `recall_for_turn` and `search_library`.
  2. Re-ingesting a modified file appends new `library:{rel_path}#chunk:*` facts without removing prior chunks for `rel_path`, leaving stale duplicates in Engram; cancelling or failing mid-ingest also leaves partial chunks without rollback.

## 4. Supporting Evidence
Pre-fix tests in [repro_wave2_memory.rs](file:///home/davidjackson/companion/crates/memory/tests/repro_wave2_memory.rs), [repro_wave2_context.rs](file:///home/davidjackson/companion/crates/context/tests/repro_wave2_context.rs), and [repro_wave2_library.rs](file:///home/davidjackson/companion/crates/library/tests/repro_wave2_library.rs) fail against baseline `ac5ce8a` ([wave2-mcl.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave2-mcl.md)):
- `repro_wave2_memory`: 5/5 failed (`50` vs `60` facts; 2nd consolidation `summarized=1`; ```` ```JSON ```` failed; oversized `facts[0]` yielded `""`; `"MÜNCHEN"`/`"münchen"` cosine `0.20`).
- `repro_wave2_context`: 3/3 failed (13-word bio `TemporaryContext, uncertain=false`; missing `response_format` + ```` ```JSON ```` failure; `estimated_tokens=1670 > 800` + `Error` leak).
- `repro_wave2_library`: 5/6 failed (`scan #3` re-announced `notes.md`; `ephemeral.md` stayed in `list_files`; `locked_dir` aborted `scan_once`; Persona B got `0` hits; re-ingest retained `OLD_UNIQUE_MARKER_111`).

## 5. Existing Behavior vs. Desired Behavior
| Issue | Existing Behavior | Desired Behavior |
|---|---|---|
| `ISS-014` | `list_persona_facts` caps at 50; `consolidate_persona` re-summarizes every 5m | Paginates all facts (`>50`); idempotent guard skips redundant `Summarize`/`Reflect` |
| `ISS-015` | No `response_format`/prose extraction; unsynchronized vector cache & `"default:"` fallback; `break` on oversized fact; ASCII embedder | `response_format` + balanced JSON extractor; serialized DB+cache + scope error; `continue` on oversized fact; Unicode `to_lowercase()` + char trigrams + 1-char tokens |
| `ISS-016` | Operational keywords pre-empt personal; `>=12`-word fallback `uncertain=false`; Tier-2 lacks `response_format` | Semantic/relationship before operational; unmatched `>=12`-word `uncertain=true`; `response_format` + 256 cap + robust JSON parse |
| `ISS-017` | `.max(512)` override; Priority 1 unbounded; oversized latest turn overflows; empty system msg; leaks `Error`/`Cancelled`/`Streaming` | Strict `max_context - reserve` ceiling; clean truncation of oversized blocks/turns; omit empty system; `Completed`-only history |
| `ISS-018` | `New`/`Failed` re-hashed/re-announced; deleted files stale; subdir error aborts scan; blocking un-cancellable ingest; per-page PDF cap | Skip unchanged `New`/`Failed`; prune deleted rows/stability; isolated `symlink_metadata`+canonical walk; `op_lock` + canonical upsert + `mark_ingested` decline guard; cancellable spawned ingest; cumulative 16 MiB + page-tolerant PDF |
| `ISS-019` | Library chunks locked to ingesting `persona_id`; re-ingest keeps stale chunks & partial chunks on fail | Shared `Scope::user("companion","library")` queried by `recall_for_turn` & `search_library`; persona memories remain isolated; atomic chunk replace/rollback |

## 6. Proposed Technical Correction
1. **`ISS-014` (`crates/memory/src/service.rs`)**:
   - Add paginated helper `list_scoped_facts_all(scope, tier)` looping `FactFilter` with `limit: 200, offset` until a page returns `< 200`, and use it in `list_persona_facts`.
   - In `consolidate_persona`: list all `Conversation` facts for `persona_id` via `list_scoped_facts_all`; count unsummarized (`f.metadata.get("summarized").and_then(|v| v.as_bool()) != Some(true)`). If `< 25`, omit `ConsolidationOp::Summarize` from `cfg.enabled_ops` (`Vec<ConsolidationOp>`). Confirmed in `jamjet-engram 0.5.0`: `op_reflect` sets `fact.source = Some("consolidation:reflect".to_string())` and triggers at `ConsolidationConfig::reflect_min_facts` (`10`); check `Knowledge` facts created after the latest `"consolidation:reflect"` fact and omit `ConsolidationOp::Reflect` if `< cfg.reflect_min_facts`.
2. **`ISS-015` (`crates/memory/Cargo.toml`, `crates/memory/src/{llm_adapter.rs,vector_store.rs,service.rs,embedder.rs}`)**:
   - Add `tokio = { workspace = true }` to `[dependencies]` in `crates/memory/Cargo.toml` (already in `[dev-dependencies]` and workspace dependencies).
   - In `DreadnoughtLlmAdapter::structured_output`: set `response_format: Some(serde_json::json!({"type": "json_object"}))` and parse via `extract_json_value(&res.content)` supporting case-insensitive ```json fences and a balanced `{...}`/`[...]` scanner over surrounding prose that tracks JSON string literals (`"..."` with `\\`/`\"` escapes).
   - In `ScopedSqliteVectorStore`: add `write_gate: tokio::sync::Mutex<()>` serializing `upsert`, `delete`, and `delete_by_scope` across SQLite + in-memory `partitions`; update `org_id` and `user_id` in `ON CONFLICT(fact_id) DO UPDATE`; remove `id` from any stale partition bucket before inserting into `sk`; in `resolve_scope_for_fact`, validate `!sk.trim().is_empty() && sk.contains(':')` (with non-empty `org`) before accepting `metadata["scope_key"]`, and return `Err(MemoryError::NotFound(...))` when neither valid `metadata["scope_key"]` nor `facts` row exists instead of `"default:"`.
   - In `format_recalled_context`: replace `break;` with `continue;` when `used + cost > token_budget`, and pre-check `used` against `token_budget`.
   - In `DeterministicLexicalEmbedder::embed_one`: use `text.to_lowercase()`, retain all non-empty alphanumeric tokens (`!t.is_empty()`, covering 1-char tokens like `"C"`), and compute character 3-grams over `tok.chars().collect::<Vec<char>>().windows(3)` encoded as UTF-8.
3. **`ISS-016` (`crates/context/src/{classifier.rs,llm_tier.rs}`)**:
   - In `classify_rules`: evaluate `RelationshipHistory` and `LongTermSemantic` markers *before* `AlwaysInjectedOperational` substrings so turns like `"I prefer quiet hours..."` classify as `LongTermSemantic`; for unmatched fallback turns (both `< 12` and `>= 12` words), return `confidence: 0.58` (`uncertain: true`) with `TemporaryContext` so Tier-2 can disambiguate substantive statements.
   - In `disambiguate_with_dreadnought`: set `max_completion_tokens: Some(256)`, `response_format: Some(serde_json::json!({"type": "json_object"}))`, extract JSON robustly (case-insensitive ```json fence + string-aware balanced `{...}` prose extraction), and match `parsed.category.trim().to_ascii_lowercase().as_str()`.
4. **`ISS-017` (`crates/context/src/assembler.rs`)**:
   - Compute `let total_budget = self.config.max_context_tokens.saturating_sub(self.config.completion_reserve_tokens);` (remove `.max(512)`). When `total_budget <= 4`, return an empty `AssembledPrompt { messages: Vec::new(), estimated_tokens: 0, retained_history_turns: 0 }` so `estimated_tokens <= total_budget` always holds.
   - Pack Priority 1 (`persona_system_prompt`, `emotion_prose`) capped cleanly at `total_budget` (truncating cleanly on char boundary if Priority 1 alone exceeds `total_budget - 4`). Subtract actual Priority 1 tokens to compute remaining budget for Priority 2 (`op_budget.min(remaining)`), Priority 3 (`mem_budget.min(remaining)`), and Priority 4 history.
   - Truncate an oversized Priority 2 piece or oversized latest `Completed` turn with `"..."` if no prior turns fit and `remaining_history_budget > 6`, so `estimated_tokens <= total_budget` always holds.
   - Filter `inputs.history` to `msg.status == MessageStatus::Completed && !msg.content.trim().is_empty()`. Omit the `"system"` message from `messages` if `sys_content.is_empty()` (`sys_tokens = 0`).
5. **`ISS-018` (`crates/library/src/{scanner.rs,ingest.rs,service.rs}`, `crates/storage/src/repo_library.rs`, `crates/app/src/commands.rs`)**:
   - In `LibraryScanner::scan_once`: skip `New` and `Failed` records when `rec.size_bytes == file.size_bytes && rec.mtime_ns == file.mtime_ns` (updating `stability` cleanly and avoiding re-hash/re-announcement); use `upsert_file_canonical` on insert/update; when directory traversal had zero `read_dir` errors, delete SQLite `library_files` rows absent from the discovered `rel_path` set and prune `stability` keys absent on disk.
   - In `walk_dir`: use `fs::symlink_metadata(&path)`, canonicalize visited directories into a `HashSet<PathBuf>` to prevent symlink loops, and log `tracing::warn!` + `continue` on broken symlinks or unreadable entries/subdirs (recording `had_dir_error = true` so missing-file reconciliation does not delete files inside an unreadable subtree).
   - In `LibraryService::ingest_file`: acquire `let _guard = self.op_lock.lock().await;`. In `LibraryRepository::mark_ingested`: add `AND status != 'declined'` and check `rows_affected() == 0`.
   - In `ingest.rs`: pass `cancellable: true` to `progress.start(...)`; in `extract_text_from_file` for `"pdf"`, track `cumulative_bytes`, compute `remaining = MAX_PDF_DECOMPRESSED_BYTES.saturating_sub(cumulative_bytes)`, `if remaining == 0 { break; }` cleanly before calling `doc.extract_text_with_limit(&[page], remaining)`, and log+skip individual corrupt pages (`warn!`), returning `PdfExtraction` only if `Document::load` fails or all pages yield empty text.
   - In `commands.rs` (`UiCommand::IngestLibraryFile`): `tokio::spawn` ingestion + post-ingest UI emissions so `handle_ui_command` returns immediately.
6. **`ISS-019` (`crates/memory/src/service.rs`, `crates/library/src/{ingest.rs,service.rs}`)**:
   - Define `pub fn library_scope() -> Scope { Scope::user(ORG_ID, "library") }` in `crates/memory/src/service.rs` (re-exported in `lib.rs`). Add `store_library_chunk(text, provenance)`, `recall_library(query, max_results)`, paginated `list_library_chunk_ids(rel_path)` (using `list_scoped_facts_all` so `> 50` chunks are never truncated), and `rollback_fact_ids(&[FactId])` (invalidating facts + deleting vectors).
   - In `EngramMemoryService::recall_for_turn(persona_id, query, max_results)`: query `persona_scope(persona_id)` and `library_scope()`, retain strict scope membership (`p_scope.contains(&f.scope) || lib_scope.contains(&f.scope)`), deduplicate by `FactId`, rank with `q_vec = self.embedder.embed_one(query)` cosine similarity (falling back to `self.embedder.embed_one(&f.text)` if `f.embedding.len() != q_vec.len()`), and truncate to `max_results.max(1)`. `delete_persona_memory` still deletes only `persona_scope(persona_id)`.
   - In `LibraryService::search_library`: query `self.memory.recall_library(query, ...)` directly (`persona_id` parameter retained for API compatibility).
   - In `ingest.rs`: before `perform_ingest`, `run_ingestion` snapshots `prior_ids = memory.list_library_chunk_ids(&rec.rel_path).await?` (paginated). `perform_ingest` extracts/chunks first and inserts new chunks into `library_scope()` collecting `inserted_ids`, rolling back `inserted_ids` immediately on error or cancellation so `prior_ids` stay untouched. In `run_ingestion`, after `perform_ingest` returns `Ok((hash, chunk_count, inserted_ids))`, call `repo.mark_ingested(...)`: if `mark_ingested` fails (e.g., concurrent `Declined` conflict), roll back `inserted_ids`, call `repo.mark_failed(...)` + `op.fail(msg)`, and return `Err(err)`; only after `mark_ingested` returns `Ok(())`, delete `prior_ids` via `rollback_fact_ids(&prior_ids)` and call `op.complete()`.

## 7. Affected Files, Functions & Line References
- `crates/memory/Cargo.toml`: promote `tokio = { workspace = true }` to `[dependencies]`.
- `crates/memory/src/service.rs`: `recall_for_turn` (`L81-98`), `format_recalled_context` (`L102-129`), `consolidate_persona` (`L189-209`), `list_persona_facts` (`L212-218`).
- `crates/memory/src/llm_adapter.rs`: `structured_output` (`L54-84`), `strip_markdown_json_fence` (`L87-96`).
- `crates/memory/src/vector_store.rs`: `ScopedSqliteVectorStore` (`L25-29`), `resolve_scope_for_fact` (`L74-111`), `upsert` (`L158-213`), `delete` (`L280-295`), `delete_by_scope` (`L297-324`).
- `crates/memory/src/embedder.rs`: `embed_one` (`L33-68`).
- `crates/memory/src/lib.rs`: re-export `library_scope` (`L20`).
- `crates/context/src/classifier.rs`: `classify_rules` (`L115-235`).
- `crates/context/src/llm_tier.rs`: `disambiguate_with_dreadnought` (`L26-84`).
- `crates/context/src/assembler.rs`: `ContextAssembler::assemble` (`L80-169`).
- `crates/library/src/scanner.rs`: `scan_once` (`L71-217`), `collect_metadata` (`L241-249`), `walk_dir` (`L251-307`).
- `crates/library/src/ingest.rs`: `run_ingestion` (`L27-76`), `perform_ingest` (`L78-142`), `extract_text_from_file` (`L144-187`).
- `crates/library/src/service.rs`: `ingest_file` (`L116-132`), `search_library` (`L135-161`).
- `crates/storage/src/repo_library.rs`: `mark_ingested` (`L198-223`), additive `delete_by_rel_path`.
- `crates/app/src/commands.rs`: `UiCommand::IngestLibraryFile` (`L202-214`).

## 8. Architectural & Layering Implications
Respects the strict unidirectional DAG in `docs/architecture.md` (which already specifies `Personal Library | Global index; facts tagged with provenance` at `L108`): `storage` remains Layer 1, `memory`/`context`/`library` remain Layer 2, `app` remains Layer 4. Adding `tokio = { workspace = true }` to `crates/memory/Cargo.toml` `[dependencies]` introduces zero new external crates (`tokio` is already in `crates/memory` `[dev-dependencies]` and workspace dependencies). `#![deny(missing_docs)]`, `#![forbid(unsafe_code)]`, and `<= 500` lines/file are preserved.

## 9. Performance & Resource Implications
- Skipping unchanged `New`/`Failed` files eliminates redundant SHA-256 disk reads every 10s heartbeat.
- Idempotent `consolidate_persona` guards eliminate unnecessary 5-minute LLM calls and unbounded Knowledge table growth.
- Cumulative 16 MiB PDF ceiling prevents O(pages × 16 MiB) RAM spikes on multi-hundred-page PDFs.
- Non-blocking `tokio::spawn` in `commands.rs` prevents multi-second stalls on `SendMessage` / `SwitchPersona`.

## 10. Compatibility & Migration Implications
- Zero SQLite migrations required (`001`..`005` untouched).
- `LibraryService::search_library` retains its `(persona_id, query, limit)` signature for caller compatibility (`agents`, `library_tests.rs`).

## 11. Regression Risks & Mitigations
- **Risk**: Shared `library_scope` leaking into persona-only tests or `delete_persona_memory` deleting library chunks. **Mitigation**: `library_scope()` uses `user_id = Some("library")` (distinct from UUID `PersonaId`s), so `delete_persona_memory(pid)` never touches library chunks and `persona_scope(p_a)` never leaks to `p_b`.
- **Risk**: `op_lock` held during `ingest_file` blocking `scan_once` if ingestion is slow. **Mitigation**: `ingest_file` holds `op_lock` for mutual exclusion with `scan_once`/`defer_file`/`decline_file`, while `commands.rs` runs `UiCommand::IngestLibraryFile` inside `tokio::spawn` so the UI command loop remains non-blocking.
- **Risk**: File deletion reconciliation removing rows when a parent subdir had `PermissionDenied`. **Mitigation**: Track `partial_scan` flag when any `read_dir` fails and suppress deletion of paths under failed directories (or skip global deletion when `partial_scan` is true).

## 12. Alternatives Considered & Rejections
1. **Storing duplicate copies of library chunks in every persona's scope**: Rejected due to O(personas × chunks) bloat and stale chunks when personas are created later.
2. **Forking `jamjet-engram` to fix `FactFilter::limit` and `op_summarize`**: Rejected per pinned `Cargo.toml:46`; pagination + pre-check guards in `companion-memory` solve both cleanly.

## 13. Testing Methodology
Unit tests and integration/E2E suites across `companion-memory`, `companion-context`, `companion-library`, `companion-storage`, and `companion` (`e2e_phase3.rs`), covering pagination, LLM fence/prose parsing, concurrency, token budgets, Unicode embedding, scanner edge cases, PDF limits, rollback, and cross-persona library recall without personal memory leakage.

## 14. Acceptance Criteria
1. All tests in `repro_wave2_memory.rs`, `repro_wave2_context.rs`, and `repro_wave2_library.rs` pass.
2. Existing isolation & E2E suites (`memory_isolation_tests.rs`, `library_tests.rs`, `e2e_phase3.rs`, `e2e_phase2_persona.rs`, `e2e_phase5_agents.rs`) pass with zero regressions.
3. Additional Stage B tests verify: `ScopedSqliteVectorStore` concurrent `upsert`/`delete` consistency, `org_id`/`user_id` update on conflict, and error on missing scope; `PersistenceClassifier` prioritizes `"I prefer quiet hours..."` as `LongTermSemantic`; `ContextAssembler` handles `max_context=300, reserve=100`, omits empty system message, and truncates oversized latest turn; `LibraryScanner` preserves `Declined` and tolerates single corrupt PDF page + enforces 16 MiB cumulative PDF cap; `ingest_file` cancellation/failure rolls back partial chunks; `mark_ingested` refuses `Declined`.
4. `./scripts/verify.sh` passes all 8 gates.

## 15. Rollback Strategy
Self-contained service, repository, and `commands.rs` changes with zero schema migrations; `git revert` restores baseline cleanly.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/memory/Cargo.toml` (add `tokio = { workspace = true }` to `[dependencies]`), `crates/memory/src/{lib.rs,service.rs,llm_adapter.rs,vector_store.rs,embedder.rs}`, `crates/context/src/{classifier.rs,llm_tier.rs,assembler.rs}`, `crates/library/src/{scanner.rs,ingest.rs,service.rs}`, `crates/storage/src/repo_library.rs`, `crates/app/src/commands.rs` (`UiCommand::IngestLibraryFile`), and additive tests in `crates/{memory,context,library,app}/tests/`.
- **Prohibited Modifications**: Do NOT edit root `Cargo.toml`, add new external crates, edit migrations `001`..`005`, `crates/ui/**`, `crates/verify/**`, `crates/agents/**`, or `jamjet-engram`. Zero files `> 500` lines.
- **Preserved Interfaces**: Existing public signatures on `EngramMemoryService`, `ContextAssembler`, `PersistenceClassifier`, `disambiguate_with_dreadnought`, `LibraryService`, and `LibraryRepository` remain backward-compatible (additive `library_scope`, `store_library_chunk`, `recall_library`, `list_library_chunk_ids`, `rollback_fact_ids`, `delete_by_rel_path` allowed).
- **Tests That Must Pass**: `cargo test -p companion-memory -p companion-context -p companion-library -p companion-storage -p companion --test e2e_phase3`, plus `./scripts/verify.sh`.

## 17. Sign-Off Checklist
- [ ] `ISS-014`..`ISS-019` implemented strictly within §16 Contract
- [ ] All pre-fix reproduction and §14 acceptance tests pass
- [ ] Zero files > 500 lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
