# Design Spec: `crates/core` & `crates/storage`

## 1. `crates/core` — Domain Primitives, Config & Event Bus

### Responsibilities & Boundaries
- Owns canonical strongly typed IDs, TOML configuration schemas, domain error types, and the typed in-process `EventBus`.
- Zero dependencies on `gpui`, `sqlx`, `reqwest`, `rig-*`, or `jamjet-engram`.

### Core Types
- **IDs (`ids.rs`):** Newtypes wrapping `uuid::Uuid` (`Serialize`, `Deserialize`, `Display`, `Hash`, `Eq`):
  - `PersonaId`, `ConversationId`, `MessageId`, `OperationId`, `TaskId`, `EventId`, `RoutineId`, `BeaconId` (UUIDv7), `LibraryFileId`, `ToolExecutionId`.
- **Config (`config.rs`):** Root `AppConfig` serialized to `~/.config/dreadnought-chat/config.toml`:
  - `EngineConfig`: `base_url` (default `http://127.0.0.1:1234`, overridden by `DREADNOUGHT_URL`), `api_key: Option<String>`, `model_id: Option<String>`, `request_timeout_secs`, `connect_timeout_secs`.
  - `TypographyConfig`: 5 independent `FontRoleConfig` entries (`ui`, `chat_body`, `headings`, `monospace`, `code_blocks`), each specifying `family`, `size_px`, `weight`, `line_height`, `fallbacks: Vec<String>`, plus `fonts_dir: PathBuf`.
  - `ProgressConfig`: `visibility_threshold_ms` (default `500`).
  - `VerifyConfig`: `enabled_by_default`, `max_questions`, `max_tokens_per_step`.
  - `BeaconsConfig`: `quiet_hours_start`, `quiet_hours_end`, `focus_mode`, `reduced_motion`, `toast_timeout_secs`, `context_injection_limit`, `context_min_salience`.
  - `StorageConfig`: `database_path`, `busy_timeout_ms`.
- **Event Bus (`events.rs`):** `tokio::sync::broadcast::Sender<DomainEvent>` wrapped in `EventBus`:
  - `DomainEvent` variants: `EngineHealthChanged`, `PersonaSwitched`, `EmotionUpdated`, `LibraryFilesDetected`, `VerificationCompleted`, `MemoryConsolidated`, `CalendarDue`, `TaskStateChanged`, `AgentActionRequired`, `BeaconChanged`.

---

## 2. `crates/storage` — Transactional SQLite WAL Persistence

### Responsibilities & Boundaries
- Owns the `sqlx::SqlitePool`, connection pragmas, startup integrity verification, versioned SQL migrations, and typed transactional repository structs.
- Never depends on `ui`, `engine`, or orchestration crates.

### Connection & Pragmas (`pool.rs`)
- `SqliteConnectOptions` with:
  - `journal_mode(SqliteJournalMode::Wal)`
  - `synchronous(SqliteSynchronous::Normal)`
  - `foreign_keys(true)`
  - `busy_timeout(Duration::from_millis(5000))`
  - `create_if_missing(true)`
- Startup verification runs `PRAGMA integrity_check;` and fails fast with `StorageError::IntegrityCheckFailed` if result != `"ok"`.
- Max connections: `8` (single writer serialized cleanly by SQLite WAL + `busy_timeout`; concurrent readers never block).

### Versioned Schema Migrations (`migrations/`)
1. **`001_foundation.sql`**:
   - `app_state (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL)`
   - `personas (id TEXT PRIMARY KEY, schema_version INTEGER NOT NULL, name TEXT NOT NULL, system_prompt TEXT NOT NULL, portrait_path TEXT, voice_config_json TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)`
   - `conversations (id TEXT PRIMARY KEY, persona_id TEXT NOT NULL REFERENCES personas(id) ON DELETE CASCADE, title TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)`
   - `messages (id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, persona_id TEXT NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, reasoning_content TEXT, status TEXT NOT NULL, token_count INTEGER, created_at TEXT NOT NULL)`
   - `tool_executions (id TEXT PRIMARY KEY, message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE, tool_name TEXT NOT NULL, args_json TEXT NOT NULL, result_json TEXT, error_text TEXT, duration_ms INTEGER, status TEXT NOT NULL, created_at TEXT NOT NULL)`
   - `message_verifications (message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, questions_json TEXT NOT NULL, evidence_json TEXT NOT NULL, discrepancies_json TEXT NOT NULL, revised INTEGER NOT NULL, created_at TEXT NOT NULL)`
   - `emotion_snapshots (persona_id TEXT PRIMARY KEY REFERENCES personas(id) ON DELETE CASCADE, snapshot_json TEXT NOT NULL, updated_at TEXT NOT NULL)`
2. **`002_library.sql`**:
   - `library_files (id TEXT PRIMARY KEY, path TEXT UNIQUE NOT NULL, size_bytes INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, extension TEXT NOT NULL, status TEXT NOT NULL, content_hash TEXT, declined_at TEXT, deferred_until TEXT, last_ingested_at TEXT, chunk_count INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL)`
3. **`003_calendar.sql`**:
   - `calendar_events (id TEXT PRIMARY KEY, title TEXT NOT NULL, description TEXT, starts_at TEXT NOT NULL, ends_at TEXT NOT NULL, timezone TEXT NOT NULL, rrule TEXT, status TEXT NOT NULL, linked_task_id TEXT, routine_id TEXT, reminder_minutes INTEGER, updated_at TEXT NOT NULL)`
   - `tasks (id TEXT PRIMARY KEY, title TEXT NOT NULL, description TEXT, priority INTEGER NOT NULL, due_at TEXT, status TEXT NOT NULL, parent_task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE, linked_event_id TEXT, routine_id TEXT, completed_at TEXT, updated_at TEXT NOT NULL)`
   - `task_dependencies (task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, depends_on_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, PRIMARY KEY (task_id, depends_on_task_id))`
   - `routines (id TEXT PRIMARY KEY, title TEXT NOT NULL, rrule TEXT NOT NULL, timezone TEXT NOT NULL, target_kind TEXT NOT NULL, template_json TEXT NOT NULL, last_materialized_until TEXT, enabled INTEGER NOT NULL DEFAULT 1)`
   - `reminders (id TEXT PRIMARY KEY, source_kind TEXT NOT NULL, source_id TEXT NOT NULL, fire_at TEXT NOT NULL, fired_at TEXT, dismissed_at TEXT)`
4. **`004_beacons.sql`**:
   - `attention_beacons`, `beacon_events`, `beacon_rules` (detailed in `docs/design/attention-beacons.md`).
5. **`005_engram_vectors.sql`**:
   - `engram_vectors (fact_id TEXT PRIMARY KEY, scope_key TEXT NOT NULL, org_id TEXT NOT NULL, user_id TEXT, embedding_blob BLOB NOT NULL, norm REAL NOT NULL, metadata_json TEXT NOT NULL, updated_at TEXT NOT NULL)` with `INDEX idx_engram_vectors_scope ON engram_vectors(scope_key)`.

### Anti-Redundant-Write Invariant
Repositories compare canonical hashes or `updated_at`/dirty flags before issuing `UPDATE` for periodic heartbeat flushes (e.g., emotion snapshots, window state), preventing unnecessary WAL churn.
