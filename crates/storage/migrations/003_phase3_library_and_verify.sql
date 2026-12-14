-- Phase 3 schema: personal library file tracking & Chain of Verification report provenance

CREATE TABLE IF NOT EXISTS library_files (
    id TEXT PRIMARY KEY,
    rel_path TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    content_hash TEXT,
    extension TEXT NOT NULL,
    status TEXT NOT NULL,
    deferred_until TEXT,
    declined_at TEXT,
    chunk_count INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_library_files_status
    ON library_files(status, updated_at DESC);

ALTER TABLE message_verifications
    ADD COLUMN report_json TEXT NOT NULL DEFAULT '{}';
