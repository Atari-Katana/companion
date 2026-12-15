# System Architecture Map

- **Workspace:** 16 Rust crates (`edition = "2024"`, `rust-version = "1.99.1"`), GPUI 0.2.2 desktop UI + Tokio multi-thread background runtime + SQLite WAL persistence + Dreadnought HTTP/SSE inference server.
- **Entrypoints:**
  - Binary: `crates/app/src/main.rs` (`--config`, `--dreadnought-url`, `--smoke-headless`) -> `AppRuntime::start` (`crates/app/src/runtime.rs`) -> `gui::run_desktop` (`crates/app/src/gui.rs`).
  - Bridge: Bounded `tokio::sync::mpsc` (`UiCommand` 128, `UiEvent` 512) + `tokio::sync::watch` (`ProgressSnapshot`, `HeartbeatDiagnostics`).
- **Storage Systems:**
  - SQLite (`crates/storage/migrations/001`–`005`) with WAL, `PRAGMA foreign_keys = ON`, 8-connection pool.
  - Engram vector/fact/graph tables (`jamjet-engram 0.5.0` + `ScopedSqliteVectorStore`) in the same SQLite database.
  - Filesystem: `config.toml`, `~/library` monitored directory, user fonts directory.
- **Concurrency & Thread Isolation:**
  - GPUI main thread: `ChatWorkspaceView`, `ProgressWindowView`, `FontManager`. Zero blocking DB/HTTP I/O allowed.
  - Tokio pool (4 workers): command loop (`commands*.rs`), turn/agent/verify runners (`turn_runner.rs`, `agent_runner.rs`, `verify_runner.rs`), `HeartbeatService` (1s tick), `ProgressService` (50ms monitor), `EventBus` beacon listener.
