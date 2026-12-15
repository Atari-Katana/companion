# Repository Audit Coverage Matrix

| Crate | Source Audit | Tests Inspected / Verified | Benches Present | Status |
|---|---|---|---|---|
| `crates/core` | 100% (`src/**`) + §21 panic/lock | Unit tests | No | Audited (ISS-006,021) |
| `crates/storage` | 100% (`src/**`, `migrations/001..006`) + §21 | Persistence & migration tests | `sqlite_bench` | Audited (ISS-001,003,005,009,021) |
| `crates/engine` | 100% (`src/**`) + §21 panic/lock | Unit + Contract tests | `stream_bench` | Audited (ISS-010) |
| `crates/heartbeat` | 100% (`src/**`) + §21 panic/lock | Integration tests | `heartbeat_bench` | Audited (ISS-007) |
| `crates/progress` | 100% (`src/**`) + §21 panic/lock | Integration tests | No | Audited (ISS-008) |
| `crates/emotion` | 100% (`src/**`) + §21 panic/lock | Unit + Wave 1 repro/accept | `emotion_bench` | Audited (ISS-004) |
| `crates/memory` | 100% (`src/**`) + §21 panic/lock | Unit + Isolation + Wave 2 | `vector_bench` | Audited (ISS-014,015,019) |
| `crates/persona` | 100% (`src/**`) + §21 panic/lock | Atomic switch + Wave 1/5 | No | Audited (ISS-002,003,005,033,034) |
| `crates/library` | 100% (`src/**`) + §21 panic/lock | Library + Wave 2 tests | `library_bench` | Audited (ISS-018,019,032) |
| `crates/context` | 100% (`src/**`) + §21 panic/lock | Unit + Wave 2 tests | `context_bench` | Audited (ISS-016,017) |
| `crates/verify` | 100% (`src/**`) + §21 panic/lock | Blind CoV + Wave 2 tests | No | Audited (ISS-012) |
| `crates/calendar` | 100% (`src/**`) + §21 panic/lock | Calendar + Wave 3/5 tests | `calendar_bench` | Audited (ISS-020,032) |
| `crates/beacons` | 100% (`src/**`) + §21 panic/lock | Beacons + Wave 3/5 tests | `beacons_bench` | Audited (ISS-021,022,032) |
| `crates/agents` | 100% (`src/**`) + §21 panic/lock | Agent + Wave 2/5 tests | `agents_bench` | Audited (ISS-011,013,032) |
| `crates/ui` | 100% (`src/**`) + §21 panic/lock | Unit (4) + GPUI/Wave 4/5 | No | Audited (ISS-026..032) |
| `crates/app` | 100% (`src/**`) + §21 panic/lock | E2E + Wave 3/4 + `--smoke-headless` | `throughput_bench` | Audited (ISS-005,010,012,023..025,033) |

## Unexamined / Partial Areas
- Live Wayland/X11 interactive desktop window rendering & pointer-click loop (covered headlessly via `#[gpui::test]` and `--smoke-headless`).
- Live remote Dreadnought GPU inference against `Qwen3.5-9B-nvfp4` (covered via scripted Axum mock/contract SSE servers).
- Automated `cargo-llvm-cov`, `cargo-mutants`, `cargo-audit`, and `perf` (tools absent from host toolchain; manual mutation spot-checks and `Cargo.lock` inspection substituted).
