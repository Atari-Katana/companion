//! SQLite connection pool, WAL pragmas, startup integrity check, and versioned migrations.
//!
//! 1. Responsibility: Opens SQLite pools with WAL/foreign-key pragmas, verifies integrity, and runs migrations.
//! 2. Why it exists: Guarantees crash-safe transactional persistence across restarts.
//! 3. Architectural boundaries: Infrastructure layer; owns `sqlx::SqlitePool`.
//! 4. Dependencies: `sqlx`, `tracing`, `chrono`, `crate::error`.
//! 5. Relationships: Passed into repositories such as `ChatRepository`.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::Utc;
use sqlx::Row;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

use crate::error::StorageError;

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "001_foundation",
        sql: include_str!("../migrations/001_foundation.sql"),
    },
    Migration {
        version: 2,
        name: "002_phase2_personas_and_vectors",
        sql: include_str!("../migrations/002_phase2_personas_and_vectors.sql"),
    },
    Migration {
        version: 3,
        name: "003_phase3_library_and_verify",
        sql: include_str!("../migrations/003_phase3_library_and_verify.sql"),
    },
    Migration {
        version: 4,
        name: "004_phase4_calendar",
        sql: include_str!("../migrations/004_phase4_calendar.sql"),
    },
    Migration {
        version: 5,
        name: "005_phase6_beacons",
        sql: include_str!("../migrations/005_phase6_beacons.sql"),
    },
    Migration {
        version: 6,
        name: "006_beacon_scope_isolation",
        sql: include_str!("../migrations/006_beacon_scope_isolation.sql"),
    },
    Migration {
        version: 7,
        name: "007_rename_beacons_to_signals",
        sql: include_str!("../migrations/007_rename_beacons_to_signals.sql"),
    },
    Migration {
        version: 8,
        name: "008_mgi_epistemic_temporal",
        sql: include_str!("../migrations/008_mgi_epistemic_temporal.sql"),
    },
];

/// Managed SQLite WAL database pool.
#[derive(Debug, Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Opens or creates a file-backed SQLite database in WAL mode with integrity check and migrations.
    pub async fn open(path: &Path, busy_timeout_ms: u64) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| StorageError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_millis(busy_timeout_ms.max(500)))
            .pragma("cache_size", "-4096")
            .pragma("temp_store", "MEMORY")
            .pragma("mmap_size", "67108864")
            .pragma("wal_autocheckpoint", "1000");

        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await?;

        Self::init_pool(pool).await
    }

    /// Opens an in-memory SQLite database for isolated unit and integration tests.
    pub async fn open_in_memory() -> Result<Self, StorageError> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?
            .foreign_keys(true)
            .synchronous(SqliteSynchronous::Normal)
            .pragma("temp_store", "MEMORY");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        Self::init_pool(pool).await
    }

    async fn init_pool(pool: SqlitePool) -> Result<Self, StorageError> {
        let row = sqlx::query("PRAGMA integrity_check;")
            .fetch_one(&pool)
            .await?;
        let check: String = row.try_get(0)?;
        if check != "ok" {
            return Err(StorageError::IntegrityCheckFailed(check));
        }

        let db = Self { pool };
        db.run_migrations().await?;
        tracing::debug!("SQLite database initialized and integrity check passed");
        Ok(db)
    }

    async fn run_migrations(&self) -> Result<(), StorageError> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );",
        )
        .execute(&self.pool)
        .await?;

        for migration in MIGRATIONS {
            let applied: Option<i64> =
                sqlx::query_scalar("SELECT version FROM schema_migrations WHERE version = ?1;")
                    .bind(migration.version)
                    .fetch_optional(&self.pool)
                    .await?;
            if applied.is_some() {
                continue;
            }

            let mut tx = self.pool.begin().await?;
            for stmt in split_sql_statements(migration.sql) {
                if let Err(err) = sqlx::query(&stmt).execute(&mut *tx).await {
                    let _ = tx.rollback().await;
                    return Err(StorageError::MigrationFailed {
                        version: migration.version,
                        name: migration.name,
                        message: err.to_string(),
                    });
                }
            }
            sqlx::query(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3);",
            )
            .bind(migration.version)
            .bind(migration.name)
            .bind(Utc::now().to_rfc3339())
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            tracing::info!(
                version = migration.version,
                name = migration.name,
                "Applied SQLite migration"
            );
        }
        Ok(())
    }

    /// Returns the active SQLite `journal_mode` pragma value (e.g., `"wal"`).
    pub async fn journal_mode(&self) -> Result<String, StorageError> {
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode;")
            .fetch_one(&self.pool)
            .await?;
        Ok(mode)
    }

    /// Returns a reference to the underlying [`SqlitePool`].
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Closes the SQLite pool cleanly, checkpointing WAL frames.
    pub async fn close(self) {
        let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
            .execute(&self.pool)
            .await;
        self.pool.close().await;
    }
}

fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in sql.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        current.push_str(line);
        current.push('\n');
        if trimmed.ends_with(';') {
            let stmt = current.trim().to_owned();
            if !stmt.is_empty() {
                out.push(stmt);
            }
            current.clear();
        }
    }
    let trailing = current.trim().to_owned();
    if !trailing.is_empty() {
        out.push(trailing);
    }
    out
}
