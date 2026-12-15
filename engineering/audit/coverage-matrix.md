# Repository Audit Coverage Matrix

| Crate | Source Audit | Tests Inspected | Benches Present | Status |
|---|---|---|---|---|
| `crates/core` | 100% (`src/**`) | Unit tests (6) | No | Audited (ISS-006, ISS-021) |
| `crates/storage` | 100% (`src/**`, `migrations/**`) | Persistence tests (3) | `sqlite_bench` | Audited (ISS-001,003,005,009,021) |
| `crates/engine` | 100% (`src/**`) | Unit (2) + Contract (3) | `stream_bench` | Audited (ISS-010) |
| `crates/heartbeat` | 100% (`src/**`) | Integration (1) | `heartbeat_bench` | Audited (ISS-007) |
| `crates/progress` | 100% (`src/**`) | Integration (3) | No | Audited (ISS-008) |
| `crates/emotion` | 100% (`src/**`) | Unit (3) | `emotion_bench` | Audited (ISS-004) |
| `crates/memory` | 100% (`src/**`) | Unit (1) + Isolation (1) | `vector_bench` | Audited (ISS-014, ISS-015, ISS-019) |
| `crates/persona` | 100% (`src/**`) | Atomic switch (1) | No | Audited (ISS-002, ISS-003, ISS-005) |
| `crates/library` | 100% (`src/**`) | Library tests (1) | `library_bench` | Audited (ISS-018, ISS-019) |
| `crates/context` | 100% (`src/**`) | Unit (2) | `context_bench` | Audited (ISS-016, ISS-017) |
| `crates/verify` | 100% (`src/**`) | Blind CoV test (1) | No | Audited (ISS-012) |
| `crates/calendar` | 100% (`src/**`) | Calendar tests (3) | `calendar_bench` | Audited (ISS-020) |
| `crates/beacons` | 100% (`src/**`) | Beacons tests (3) | `beacons_bench` | Audited (ISS-021, ISS-022) |
| `crates/agents` | 100% (`src/**`) | Agent tests (3) | `agents_bench` | Audited (ISS-011, ISS-013) |
| `crates/ui` | 100% (`src/**`) | Unit (3) + GPUI (8) | No | Audited (ISS-026..ISS-031) |
| `crates/app` | 100% (`src/**`) | E2E suites (6) | `throughput_bench` | Audited (ISS-005,010,012,023..025) |

## Unexamined / Partial Areas
- Live Wayland/X11 desktop window interaction (only headless `#[gpui::test]` and `--smoke-headless` run without display interaction).
- Live Dreadnought GPU inference against `Qwen3.5-9B-nvfp4` (tested via contract servers unless live server is running).
