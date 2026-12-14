# Design Spec: `crates/context` — Contextual Persistence Classifier & Prompt Assembly

## 1. Responsibilities & Boundaries
- Classifies incoming user turns and completed assistant turns into a 7-category persistence taxonomy.
- Assembles the final token-budgeted prompt sent to Dreadnought, combining: Persona System Prompt, Natural-Language Emotion State, `[ACTIVE ATTENTION BEACONS]`, Upcoming Calendar/Tasks, Recalled Engram Memories, Library Context, and Rolling Conversation Window.
- Pure Rust domain/service logic; classifier tier 1 is 100% deterministic and unit-testable without any LLM.

## 2. Seven-Category Persistence Taxonomy

| # | Category | Meaning | Storage & Routing Target | Retention / Lifetime |
|---|---|---|---|---|
| 1 | `LongTermSemantic` | Stable user preferences, identity facts, technical stack, standing truths | `jamjet-engram` (`MemoryTier::Knowledge`) | Long-term, subject to consolidation decay |
| 2 | `EpisodicMemory` | Notable events, decisions made, milestones, lived experiences | `jamjet-engram` (`MemoryTier::Conversation` -> `Knowledge`) | Timestamped temporal graph + facts |
| 3 | `RelationshipHistory` | Interpersonal dynamics, tone preferences, shared callbacks, trust cues | `jamjet-engram` (`Relationship` + `Fact` category `"relationship"`) + `atrium-emotion` affect cue | Persona-scoped permanent |
| 4 | `TemporaryContext` | Current session topic clarifications, working examples, transient constraints | Rolling conversational window (`messages` SQLite history) | Bounded by session window token budget |
| 5 | `ActiveTaskContext` | Immediate multi-step coding/research problem, open tool goals | Rolling window + `MemoryTier::Working` (short TTL) | Cleared/superseded when task completes |
| 6 | `AlwaysInjectedOperational` | Active persona instructions, live Attention Beacons, imminent deadlines, safety rules | Recomputed fresh per turn in `[OPERATIONAL CONTEXT]` system block | Never duplicated into Engram facts |
| 7 | `Ephemeral` | Greetings, filler ("ok", "thanks", "lol"), transient typos, cancelled stubs | Not persisted to Engram (chat log only if turn committed) | Do not extract or embed |

## 3. Two-Tier Classification Architecture

1. **Tier 1 — Deterministic Rule & Heuristic Classifier (`classifier.rs`, zero-LLM):**
   - Evaluates syntactic & semantic cues:
     - Ephemeral patterns (short acknowledgements, greetings, empty/whitespace) -> `Ephemeral` (confidence `0.90`).
     - Preference/identity markers ("my name is", "I prefer", "always use", "never", "I work on") -> `LongTermSemantic` (confidence `0.78–0.92`).
     - Temporal/event markers ("yesterday", "today we decided", "last week", "finished") -> `EpisodicMemory`.
     - Relational cues ("remember how we", "thank you for", "you always", tone feedback) -> `RelationshipHistory`.
     - Active work markers ("right now", "this error", "fix this", "step 2", open tool calls) -> `ActiveTaskContext`.
     - Operational markers (system alerts, active beacons, calendar injections) -> `AlwaysInjectedOperational`.
     - Default fallback for normal conversational turns -> `TemporaryContext`.
   - Emits `ClassificationDecision { category, confidence: f32, uncertain: bool, rationale: &'static str }`.
   - When `confidence < 0.65`, sets `uncertain = true` and logs structured classification telemetry (`tracing::debug!`).
2. **Tier 2 — Optional Dreadnought-Assisted Disambiguation (`llm_tier.rs`):**
   - Invoked asynchronously post-turn **only** when `uncertain == true` and enabled in config, using `DreadnoughtClient::chat_complete` with `response_format: json_object` to confirm whether to promote to Engram extraction.

## 4. Token-Budgeted Prompt Assembly (`assembler.rs`)

Given `max_context_tokens` (from `/v1/models` `max_model_len`, reserving `max_completion_tokens` headroom):
1. **Priority 1 (Always Included, Capped):** Persona System Prompt + `[AFFECTIVE STATE]` (natural language from `crates/emotion`).
2. **Priority 2 (Always Operational, Capped at e.g. 10% budget):** `[ACTIVE ATTENTION BEACONS]` (top-N active `Global` + active `PersonaId` beacons with `inject_into_context == true` and `salience >= threshold`) + `[UPCOMING SCHEDULE]` (relevant calendar/tasks within horizon).
3. **Priority 3 (Budgeted ~25% remaining):** Recalled Engram Memories & Library Chunks (`crates/memory`).
4. **Priority 4 (Remaining budget):** Rolling recent conversation turns (newest-first packing so latest context is never truncated).
