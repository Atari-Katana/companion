-- Phase 6: Attention Beacons primary state, immutable audit events, and per-kind rules.

CREATE TABLE IF NOT EXISTS attention_beacons (
    id TEXT PRIMARY KEY,
    scope_key TEXT NOT NULL,
    kind_key TEXT NOT NULL,
    kind_json TEXT NOT NULL,
    severity INTEGER NOT NULL,
    state_kind TEXT NOT NULL,
    state_json TEXT NOT NULL,
    salience REAL NOT NULL,
    dedup_key TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    source_ref_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    expires_at TEXT,
    escalation_count INTEGER NOT NULL DEFAULT 0,
    inject_into_context INTEGER NOT NULL DEFAULT 1
);

CREATE INDEX IF NOT EXISTS idx_beacons_active
    ON attention_beacons(state_kind, scope_key, salience DESC);

CREATE UNIQUE INDEX IF NOT EXISTS idx_beacons_open_dedup
    ON attention_beacons(dedup_key)
    WHERE state_kind IN ('active', 'acknowledged', 'snoozed');

CREATE TABLE IF NOT EXISTS beacon_events (
    event_id TEXT PRIMARY KEY,
    beacon_id TEXT NOT NULL REFERENCES attention_beacons(id) ON DELETE CASCADE,
    from_state TEXT NOT NULL,
    to_state TEXT NOT NULL,
    actor TEXT NOT NULL,
    reason TEXT NOT NULL,
    timestamp TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_beacon_events_beacon
    ON beacon_events(beacon_id, timestamp DESC);

CREATE TABLE IF NOT EXISTS beacon_rules (
    kind_key TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 1,
    min_severity INTEGER NOT NULL DEFAULT 0,
    cooldown_secs INTEGER NOT NULL DEFAULT 300,
    quiet_hours_bypass INTEGER NOT NULL DEFAULT 0,
    inject_into_context INTEGER NOT NULL DEFAULT 1
);
