# Engineering Journal — Reconnaissance Notes

- **Date:** 2026-12-16
- **Workspace:** `/home/davidjackson/companion` (Rust edition 2024, 17 workspace crates, Rust `1.99.1`, Python `3.14.10` with `pytest`, `PyYAML`, `jsonschema`).
- **Live Inference Environment Observed:**
  - Binary: `/home/davidjackson/dreadnought/target/release/inference-serve`
  - Model: `/home/davidjackson/models/Qwen3.5-9B-nvfp4.inference` (7.16 GB NVFP4)
  - Port check: `1337`/`8080`/`11434`/`8000` currently idle; `inference-serve` can be launched explicitly on an ephemeral local port during Mode B testing.

## Key Implementation Observations from Direct Code Inspection
1. **Desktop Runtime Coupling (`crates/app`):**
   - `AppRuntime::start_with_config_path` boots SQLite, Engram, `PersonaManager`, `LibraryService`, `CalendarService`, `SignalService`, `HeartbeatService`, `ProgressService`, and `ConversationCoordinator`, returning `(AppRuntime, UiBridge)`.
   - `AppRuntime::shutdown` cleanly cancels background loops, drains coordinator lanes, flushes dirty emotion snapshots to SQLite, and closes the SQLite WAL pool. This makes true in-process/sub-process restart testing cleanly possible via `crates/eval_bridge`.
2. **Post-Turn Background Pipeline (`crates/app/src/agent_runner.rs`):**
   - After a turn completes, `spawn_post_turn_pipeline` runs asynchronously: settle sleep -> LLM disambiguation classification (if configured) -> `run_llm_emotion_appraisal` (epoch-guarded) -> `extract_turn_facts` (ONLY if `final_class.category.should_extract_to_engram()`).
   - **Important evaluation target:** If `PersistenceClassifier::classify` returns `TemporaryContext`, `ActiveTaskContext`, `AlwaysInjectedOperational`, or `Ephemeral` (and LLM disambiguation doesn't promote it), `should_extract_to_engram()` is `false` — facts are NOT automatically extracted unless the user phrases match `LongTermSemantic`/`EpisodicMemory`/`RelationshipHistory`!
3. **Emotion Lexicon vs Nuanced Emotions (`crates/emotion/src/mapper.rs`):**
   - `POSITIVE_WORDS` / `NEGATIVE_WORDS` contain specific stems (`thank`, `frustrated`, `worried`, `sad`, `angry`, etc.), while states like `relief`, `grief`, or `achievement` may or may not map cleanly without LLM appraisal. Mode A must test the exact lexicon rubric honestly and record genuine gaps!
4. **CoV Pipeline (`crates/verify/src/pipeline.rs`):**
   - Step 1 generates candidate `draft`.
   - Step 2 plans atomic verification questions from `draft`.
   - Step 3 answers each question blindly using `EngramMemoryService::recall_for_turn`, `recent_history`, `app_data_evidence`, explicitly omitting the draft (`build_blind_evidence`).
   - Steps 4 & 5 cross-check draft vs blind Q&A (`parse_cross_check_json`).
   - Step 6 revises `draft` ONLY if discrepancies exist (`was_revised = !discrepancies.is_empty()`).
5. **Verification Gate Constraint (`scripts/verify.sh`):**
   - Gate [6/8] fails if ANY `.rs`, `.md`, `.toml`, or `.sh` file anywhere outside `target/` and `.git/` exceeds 500 lines. That includes `evaluation/**/*.md` and `evaluation/results/**/*.md`. Keep all markdown documents and generated Markdown reports strictly `<= 480` lines!
