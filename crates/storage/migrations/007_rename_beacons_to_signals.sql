-- Rename Attention Beacons storage tables, columns, and indexes to Signals while preserving all rows.

DROP INDEX IF EXISTS idx_beacons_active;
DROP INDEX IF EXISTS idx_beacons_open_dedup;
DROP INDEX IF EXISTS idx_beacon_events_beacon;

ALTER TABLE attention_beacons RENAME TO signals;
ALTER TABLE beacon_events RENAME TO signal_events;
ALTER TABLE signal_events RENAME COLUMN beacon_id TO signal_id;
ALTER TABLE beacon_rules RENAME TO signal_rules;

CREATE INDEX IF NOT EXISTS idx_signals_active
    ON signals(state_kind, scope_key, salience DESC);

CREATE UNIQUE INDEX IF NOT EXISTS idx_signals_open_dedup
    ON signals(scope_key, dedup_key)
    WHERE state_kind IN ('active', 'acknowledged', 'snoozed');

CREATE INDEX IF NOT EXISTS idx_signal_events_signal
    ON signal_events(signal_id, timestamp DESC);
