-- Wave 3: Partition open beacon deduplication strictly by (scope_key, dedup_key).

DROP INDEX IF EXISTS idx_beacons_open_dedup;

CREATE UNIQUE INDEX IF NOT EXISTS idx_beacons_open_dedup
    ON attention_beacons(scope_key, dedup_key)
    WHERE state_kind IN ('active', 'acknowledged', 'snoozed');
