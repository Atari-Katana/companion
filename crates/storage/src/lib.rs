#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Transactional SQLite WAL persistence, schema migrations, and repositories.
//!
//! 1. Responsibility: Manages the SQLite connection pool, pragmas, integrity checks, and repositories.
//! 2. Why it exists: Isolates SQLite driver details (`sqlx`) from domain and UI crates.
//! 3. Architectural boundaries: Infrastructure layer; depends only on `companion-core` and `sqlx`.
//! 4. Dependencies: `sqlx`, `tokio`, `chrono`, `uuid`, `thiserror`, `tracing`.
//! 5. Relationships: Consumed by `crates/app` and domain service crates (`memory`, `persona`, `signals`, etc.).

pub mod error;
pub mod pool;
pub mod repo_calendar;
mod repo_calendar_codec;
pub mod repo_chat;
pub mod repo_library;
pub mod repo_mgi;
mod repo_mgi_backfill;
mod repo_mgi_codec;
pub mod repo_persona;
pub mod repo_signals;
mod repo_signals_codec;
mod repo_signals_queries;
pub mod repo_tools;
pub mod repo_verify;

pub use error::StorageError;
pub use pool::Database;
pub use repo_calendar::CalendarRepository;
pub use repo_chat::ChatRepository;
pub use repo_library::LibraryRepository;
pub use repo_mgi::MemoryIntegrityRepository;
pub use repo_persona::PersonaRepository;
pub use repo_signals::SignalRepository;
pub use repo_tools::ToolRepository;
pub use repo_verify::VerifyRepository;
