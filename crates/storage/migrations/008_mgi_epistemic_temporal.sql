ALTER TABLE engram_vectors ADD COLUMN is_historical INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS memory_fact_provenance (
    fact_id TEXT PRIMARY KEY,
    scope_key TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    epistemic_status TEXT NOT NULL
        CHECK (epistemic_status IN ('explicit', 'verified', 'inferred', 'hypothetical', 'unknown')),
    authority_tier INTEGER NOT NULL,
    confidence REAL,
    base_confidence REAL NOT NULL DEFAULT 0.5,
    confidence_source TEXT NOT NULL,
    source_conversation_id TEXT,
    source_message_id TEXT,
    source_persona_id TEXT,
    source_timestamp TEXT,
    source_quote_or_ref TEXT,
    extracted_at TEXT NOT NULL,
    extraction_method TEXT NOT NULL,
    supporting_evidence_ids_json TEXT NOT NULL DEFAULT '[]',
    legacy_unverified INTEGER NOT NULL DEFAULT 0
        CHECK (legacy_unverified IN (0, 1)),
    temporal_validity_kind TEXT NOT NULL DEFAULT 'current_until_superseded',
    summarized_at TEXT,
    last_decayed_at TEXT,
    invalidation_reason TEXT,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_mfp_scope_status_auth
    ON memory_fact_provenance(scope_key, epistemic_status, authority_tier DESC);

CREATE INDEX IF NOT EXISTS idx_mfp_legacy
    ON memory_fact_provenance(legacy_unverified)
    WHERE legacy_unverified = 1;

CREATE INDEX IF NOT EXISTS idx_mfp_source_conv
    ON memory_fact_provenance(source_conversation_id)
    WHERE source_conversation_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_mfp_source_msg
    ON memory_fact_provenance(source_message_id)
    WHERE source_message_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS memory_evidence_links (
    derived_fact_id TEXT NOT NULL,
    source_fact_id TEXT NOT NULL,
    scope_key TEXT NOT NULL,
    relation TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (derived_fact_id, source_fact_id, relation)
);

CREATE INDEX IF NOT EXISTS idx_mel_source_fact
    ON memory_evidence_links(source_fact_id);

CREATE INDEX IF NOT EXISTS idx_mel_scope
    ON memory_evidence_links(scope_key);

CREATE TABLE IF NOT EXISTS memory_transitions (
    id TEXT PRIMARY KEY,
    scope_key TEXT NOT NULL,
    from_fact_id TEXT,
    to_fact_id TEXT,
    transition_kind TEXT NOT NULL,
    effective_at TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    actor TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    evidence_message_id TEXT,
    conflict_id TEXT,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    CHECK (from_fact_id IS NOT NULL OR to_fact_id IS NOT NULL),
    CHECK (from_fact_id IS NULL OR to_fact_id IS NULL OR from_fact_id != to_fact_id)
);

CREATE INDEX IF NOT EXISTS idx_mt_scope_recorded
    ON memory_transitions(scope_key, recorded_at DESC);

CREATE INDEX IF NOT EXISTS idx_mt_from_fact
    ON memory_transitions(from_fact_id, effective_at DESC)
    WHERE from_fact_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_mt_to_fact
    ON memory_transitions(to_fact_id, effective_at DESC)
    WHERE to_fact_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS memory_conflicts (
    id TEXT PRIMARY KEY,
    scope_key TEXT NOT NULL,
    fact_a_id TEXT NOT NULL,
    fact_b_id TEXT NOT NULL,
    conflict_kind TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    similarity_score REAL,
    detector TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    winning_fact_id TEXT,
    resolution_note TEXT,
    detected_at TEXT NOT NULL,
    resolved_at TEXT,
    updated_at TEXT NOT NULL,
    CHECK (fact_a_id != fact_b_id)
);

CREATE INDEX IF NOT EXISTS idx_mc_scope_status
    ON memory_conflicts(scope_key, status, detected_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS idx_mc_open_pair
    ON memory_conflicts(scope_key, fact_a_id, fact_b_id)
    WHERE status = 'open';

ALTER TABLE message_verifications
    ADD COLUMN schema_version INTEGER NOT NULL DEFAULT 1;

ALTER TABLE message_verifications
    ADD COLUMN epistemic_verdict TEXT NOT NULL DEFAULT 'legacy_unverified';

ALTER TABLE message_verifications
    ADD COLUMN grounded_claim_count INTEGER NOT NULL DEFAULT 0;

ALTER TABLE message_verifications
    ADD COLUMN unverified_claim_count INTEGER NOT NULL DEFAULT 0;

ALTER TABLE message_verifications
    ADD COLUMN contradiction_count INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS verification_claim_links (
    id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES message_verifications(message_id) ON DELETE CASCADE,
    claim_index INTEGER NOT NULL,
    claim_text TEXT NOT NULL,
    claim_verdict TEXT NOT NULL,
    fact_id TEXT,
    conflict_id TEXT,
    evidence_ref TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_vcl_message
    ON verification_claim_links(message_id, claim_index ASC);

CREATE INDEX IF NOT EXISTS idx_vcl_fact
    ON verification_claim_links(fact_id)
    WHERE fact_id IS NOT NULL;
