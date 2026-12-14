-- Phase 2 schema: persona affective defaults & persistent scoped Engram vectors

ALTER TABLE personas ADD COLUMN baseline_pad_json TEXT NOT NULL DEFAULT '[0.0,0.0,0.0]';
ALTER TABLE personas ADD COLUMN decay_rate REAL NOT NULL DEFAULT 0.05;

CREATE TABLE IF NOT EXISTS engram_vectors (
    fact_id TEXT PRIMARY KEY,
    scope_key TEXT NOT NULL,
    org_id TEXT NOT NULL,
    user_id TEXT,
    embedding_blob BLOB NOT NULL,
    norm REAL NOT NULL,
    metadata_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_engram_vectors_scope ON engram_vectors(scope_key);
