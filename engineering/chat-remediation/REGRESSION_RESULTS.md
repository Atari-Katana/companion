# Regression & Benchmark Results — Chat System Architectural Remediation

- **Baseline SHA:** `012e9c6af8d3c250c8331c635e7333e818c26728`
- **Verification Scope:** Workspace offline CI + deterministic Axum mock-Dreadnought E2E/concurrency suites (`inference-serve` hardware inference offline during run).

---

## 1. Criterion Microbenchmark Comparison (Phase 10 vs. Phase 1)

Command (`012e9c6` baseline and post-remediation):
`CARGO_BUILD_JOBS=2 cargo bench -p companion-{context,engine,storage} --bench <bench> -- --warm-up-time 1 --measurement-time 2`

| Benchmark | Phase 1 Baseline (`012e9c6`) | Post-Remediation | Delta | Status |
|---|---:|---:|---:|---|
| `context_classify_turn` | `144.53 ns` | `132.15 ns` | `-7.92%` (`p < 0.05`) | Improved |
| `context_assemble_40_turns` | `7.3804 µs` | `2.6110 µs` | `-64.79%` (`p < 0.05`) | Improved |
| `reasoning_stream_parser_turn` | `568.00 ns` | `544.12 ns` | `-3.62%` (`p < 0.05`) | Improved |
| `sqlite_wal_insert_message` | `87.086 µs` | `88.302 µs` | `+1.04%` (`p = 0.33`) | Unchanged |
| `sqlite_wal_list_messages` | `101.99 ms` | `99.315 ms` | `-2.63%` (`p < 0.05`) | Improved |

## 2. Deterministic Mock-Dreadnought System Metrics (Phase 10)

Command: `CARGO_BUILD_JOBS=2 cargo test -p companion --test chat_remediation_bench -- --ignored --nocapture`
Workload: 10 sequential 64-chunk turns (`bench_turn_0..9`), 5 mid-stream cancels (`bench_cancel_0..4`), 4 parallel simultaneous conversations (`171,928 KiB` RSS peak after full `AppRuntime` + `EngramMemoryService` boot).

| Metric | Observed Value | Notes |
|---|---:|---|
| Mean Time to First Token (TTFT) | `4.202 ms` | User command dispatch -> first `StreamContentDelta` |
| Effective Token Throughput | `1,329.7 tok/s` | `640` SSE tokens across `10` end-to-end turns |
| Mean End-to-End Turn Latency | `48.131 ms` | Includes DB user/assistant writes, context assembly, SSE, finalize |
| Mean Turn Finalization Latency | `0.454 ms` | Last `StreamContentDelta` -> SQLite complete + `StreamFinished` |
| Mean Cancellation Latency | `0.315 ms` | `CancelGeneration` -> `StreamCancelled` |
| 4-Conversation Parallel Burst | `55.048 ms` | 4 simultaneous conversations (`~48 ms` single turn baseline) |
| Process `VmRSS` | `16,588 -> 171,928 KiB` | Includes initialized SQLite WAL, Engram embedder/memory, runtime |
| Live Tokio Tasks (`num_alive_tasks`) | `7 -> 17` | Stable across 4 active lanes (`+10` tasks, zero leak/runaway) |

## 3. Workspace Verification Suite (Phase 11)
- `cargo fmt --all -- --check`: `PASS` (exit 0)
- `CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets --all-features -- -D warnings`: `PASS` (0 warnings)
- `CARGO_BUILD_JOBS=2 cargo test --workspace --all-features`: `PASS` (`96` targets/doc-tests, `252` passed, `0` failed, `2` ignored: `live_chat_subsystem_soak_and_db_heal` needing live Dreadnought + `phase10_chat_subsystem_runtime_benchmark` run manually in Phase 10)
- `CARGO_BUILD_JOBS=2 ./scripts/verify.sh`: `PASS` (`ALL 8 VERIFICATION GATES PASSED`, 3m25s, including `<= 500` line gate and zero production stubs/TODOs)

## 4. Required 16-Scenario E2E & Concurrency Matrix

1. Normal conversation: `PASS` (`chat_remediation_e2e::e2e_scenarios_normal_history_cancel_replace_eof_503_and_restart`)
2. Multiple consecutive turns: `PASS` (`chat_remediation_e2e::e2e_scenarios_normal_history_cancel_replace_eof_503_and_restart`)
3. Long-running generation: `PASS` (`chat_remediation_e2e::e2e_scenarios_normal_history_cancel_replace_eof_503_and_restart`)
4. Mid-stream cancellation: `PASS` (`chat_remediation_e2e` & `chat_transport_tests`)
5. Immediate replacement generation: `PASS` (`chat_remediation_e2e` & `chat_remediation_concurrency`)
6. Conversation switching during generation: `PASS` (`chat_remediation_concurrency` & `chat_stream_ownership_tests`)
7. Independent simultaneous conversations: `PASS` (`chat_remediation_concurrency`)
8. Agent-assisted conversation: `PASS` (`chat_remediation_e2e::e2e_scenarios_agent_cov_cancel_and_post_turn_epoch_isolation`)
9. Verified conversation (CoV): `PASS` (`chat_remediation_e2e::e2e_scenarios_agent_cov_cancel_and_post_turn_epoch_isolation`)
10. Reasoning separation & history preservation: `PASS` (`chat_history_contract_tests`, `chat_remediation_e2e`)
11. Unexpected stream termination (EOF): `PASS` (`chat_remediation_e2e`, `chat_transport_tests`)
12. Engine disconnection (HTTP 503): `PASS` (`chat_remediation_e2e`)
13. Database restart & history restoration: `PASS` (`chat_remediation_e2e`)
14. Background memory & persona processing: `PASS` (`emotion_epoch_tests`, `chat_remediation_e2e`)
15. Delayed stale events (`Hydrated` / cross-thread): `PASS` (`chat_stream_ownership_tests`)
16. Duplicate completion & DB persistence failures: `PASS` (`chat_stream_ownership_tests`, `chat_remediation_concurrency`)
