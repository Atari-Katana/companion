# Benchmark Baselines & History

Machine-readable benchmark records for `dreadnought-chat` are stored in this directory (`docs/benchmarks/<YYYYMMDD>-<phase>.json`).

## Target Hardware Baseline Envelope
- **CPU:** AMD Ryzen 9 5900X (12 cores / 24 threads)
- **RAM:** 32 GB
- **GPU:** NVIDIA GeForce RTX 5060 Ti (`16311 MiB` VRAM; Vulkan `1.4.341`)
- **OS:** Linux

## Required Benchmark Record Schema

Every JSON benchmark snapshot under `docs/benchmarks/` must record an array of entries with:
```json
{
  "timestamp": "2026-12-14T00:00:00Z",
  "git_commit": "<short-sha>",
  "subsystem": "storage | engine | ui | heartbeat | library | context | beacons",
  "benchmark_name": "sqlite_message_write_p50",
  "hardware": "Ryzen 9 5900X / 32GB / RTX 5060 Ti / Linux",
  "conditions": "WAL mode, synchronous=NORMAL, 1000 seeded rows",
  "measurement": { "value": 0.0, "unit": "us" },
  "previous_measurement": null,
  "pct_change": null,
  "status": "baseline | improved | unchanged | regressed"
}
```

## Planned Subsystem Benchmarks
1. **Phase 1:** SQLite WAL read/write latency, SSE token streaming channel throughput, GPUI message-list layout latency, `HeartbeatService` tick dispatch overhead.
2. **Phase 2:** `ScopedSqliteVectorStore` cosine recall latency (1k / 10k facts), `atrium-emotion` tick & snapshot roundtrip.
3. **Phase 3:** `~/library` metadata scan (1k files), persistence classifier throughput, prompt assembly token-budget latency.
4. **Phase 4:** RFC 5545 `RRULE` expansion & DST transition evaluation latency.
5. **Phase 6:** `crates/beacons` salience evaluation & deduplicated upsert latency (100 / 1k active beacons).
