# Architecture Map (Engineering Mirror)

See [../ARCHITECTURE_MAP.md](../ARCHITECTURE_MAP.md) for the authoritative capability-to-implementation table and verified subsystem notes.

Summary of tested boundaries via `crates/eval_bridge`:
1. `UiBridge` (`UiCommand` / `UiEvent`) -> Conversation turn coordination, streaming/cancel/error persistence, conversation isolation & switching.
2. `EngramMemoryService` + `ChatRepository` + `PersistenceClassifier` -> Fact extraction, storage tiers, lexical/hybrid recall, updates, rollbacks, deletion, persona scoping.
3. `VerificationPipeline` + `VerifyRepository` -> CoV Steps 1–7, blind Step 3 draft exclusion verified against outbound HTTP requests, discrepancy detection, SQLite persistence.
4. `PersonaManager` + `PersonaEmotionSession` -> PAD trajectories, lexicon affect mapping, epoch-guarded external appraisal, heartbeat decay/longing, SQLite snapshot persistence.
5. `ContextAssembler` + `crates/context/src/history.rs` -> Priority budgeting, truncation, history normalization, ChatML escaping, token estimation.
