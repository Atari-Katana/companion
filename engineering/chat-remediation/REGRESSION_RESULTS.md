# Regression & Benchmark Results — Chat System Architectural Remediation

- **Baseline SHA:** `012e9c6af8d3c250c8331c635e7333e818c26728`
- **Final SHA:** *(Pending completion of Phase 11)*

---

## 1. Criterion Microbenchmark Comparison (Phase 10 vs. Phase 1)

| Benchmark | Phase 1 Baseline (`012e9c6`) | Post-Remediation | Delta | Status |
|---|---:|---:|---:|---|
| `context_classify_turn` | `144.53 ns` | *Pending* | — | — |
| `context_assemble_40_turns` | `7.3804 µs` | *Pending* | — | — |
| `reasoning_stream_parser_turn` | `568.00 ns` | *Pending* | — | — |
| `sqlite_wal_insert_message` | `87.086 µs` | *Pending* | — | — |
| `sqlite_wal_list_messages` | `101.99 ms` | *Pending* | — | — |

## 2. Deterministic Mock-Dreadnought System Metrics (Phase 10)
*(Pending Phase 10 measurement: TTFT, tok/s, end-to-end latency, cancellation latency, finalization latency, DB persistence latency, RSS memory, active task counts, channel backpressure.)*

## 3. Workspace Verification Suite (Phase 11)
- `cargo fmt --all -- --check`: *Pending*
- `CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets --all-features -- -D warnings`: *Pending*
- `CARGO_BUILD_JOBS=2 cargo test --workspace --all-features`: *Pending*
- `CARGO_BUILD_JOBS=2 ./scripts/verify.sh` (8/8 gates): *Pending*

## 4. Required 16-Scenario E2E & Concurrency Matrix
1. Normal conversation: *Pending*
2. Multiple consecutive turns: *Pending*
3. Long-running generation: *Pending*
4. Mid-stream cancellation: *Pending*
5. Immediate replacement generation: *Pending*
6. Conversation switching during generation: *Pending*
7. Independent simultaneous conversations: *Pending*
8. Agent-assisted conversation: *Pending*
9. Verified conversation: *Pending*
10. Reasoning separation: *Pending*
11. Unexpected stream termination: *Pending*
12. Engine disconnection: *Pending*
13. Database restart and history restoration: *Pending*
14. Background memory processing: *Pending*
15. Delayed stale events: *Pending*
16. Duplicate completion attempts: *Pending*
