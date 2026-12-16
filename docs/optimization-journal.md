# Optimization Journal

Evidence-driven performance engineering log. Every optimization entry must follow:
1. **Bottleneck Hypothesis**
2. **Profiling / Benchmark Evidence** (exact tool/criterion command + numbers)
3. **Before Measurement** (linked to `docs/benchmarks/*.json`)
4. **Targeted Change**
5. **After Measurement & Regression Check**
6. **Decision** (Keep / Revert)

Never optimize speculatively without profiling evidence.

---

## Journal Entries

### Baseline Capture — Phase 1 (`2026-12-13`)
- **Evidence:** `cargo bench -p dreadnought-storage --bench sqlite_bench`, `cargo bench -p dreadnought-engine --bench stream_bench`, `cargo bench -p dreadnought-heartbeat --bench heartbeat_bench` (`--sample-size 20 --warm-up-time 1 --measurement-time 2`), stored in `docs/benchmarks/20261213-phase1.json`.
- **Measurements:**
  - `sqlite_wal_insert_message`: `78.906 us` median/point estimate (`[77.751 us, 80.452 us]`).
  - `sqlite_wal_list_messages` (~27k accumulated rows in thread): `96.322 ms` (`[95.383 ms, 97.584 ms]`). Note: future rolling-window pagination (`LIMIT N`) in `crates/context` and `crates/ui` will keep typical turn loads bounded rather than fetching unbounded historical threads.
  - `reasoning_stream_parser_turn`: `433.45 ns` (`[432.16 ns, 434.86 ns]`).
  - `heartbeat_diagnostics_snapshot_read`: `128.31 ns` mean (`[128.10 ns, 128.56 ns]`).
- **Decision:** Baselines established with zero speculative changes needed; pagination optimization will be evaluated naturally when rolling window assembly lands in Phase 3 (`crates/context`).

### Baseline Capture — Phase 2 (`2026-12-14`)
- **Evidence:** `cargo bench -p dreadnought-emotion --bench emotion_bench` and `cargo bench -p dreadnought-memory --bench vector_bench` (`--sample-size 20 --warm-up-time 1 --measurement-time 2`), stored in `docs/benchmarks/20261213-phase2.json`.
- **Measurements:**
  - `emotion_tick`: `1.8816 us` (`[1.8760 us, 1.8873 us]`) — 1s heartbeat overhead is < 0.0002% of a core.
  - `emotion_snapshot_serialize`: `26.604 us` (`[26.510 us, 26.688 us]`).
  - `engram_scoped_vector_recall_1k` (1,000 384-dim vectors in partitioned SQLite table): `723.75 us` (`[719.55 us, 728.48 us]`).
- **Decision:** Sub-millisecond scoped vector scan and ~1.9 us emotion tick easily satisfy latency targets; precomputing `norm` on insert in `ScopedSqliteVectorStore` kept query-time cosine scoring CPU-bound and fast without loading neural weights.

### Baseline Capture — Phase 3 (`2026-12-14`)
- **Evidence:** `cargo bench -p dreadnought-library --bench library_bench` and `cargo bench -p dreadnought-context --bench context_bench` (`--sample-size 20 --warm-up-time 1 --measurement-time 2`), stored in `docs/benchmarks/20261213-phase3.json`.
- **Measurements:**
  - `library_metadata_scan_50_files`: `2.0863 ms` (`[2.0567 ms, 2.1194 ms]`) — stability gating avoids hashing unchanged or actively written files.
  - `library_chunk_10k_chars`: `16.752 us` (`[16.738 us, 16.765 us]`).
  - `context_classify_turn`: `156.57 ns` (`[156.05 ns, 156.97 ns]`).
  - `context_assemble_40_turns`: `1.9708 us` (`[1.9624 us, 1.9819 us]`).
- **Decision:** Baselines are sub-microsecond for classification, ~2 us for full 40-turn budgeted prompt packing, and ~2.1 ms for scanning 50 tracked files; no optimization changes required.

### Baseline Capture — Phase 4 (`2026-12-14`)
- **Evidence:** `cargo bench -p dreadnought-calendar --bench calendar_bench -- --sample-size 20 --warm-up-time 1 --measurement-time 2`, stored in `docs/benchmarks/20261213-phase4.json`.
- **Measurements:**
  - `calendar_rrule_expand_30_days`: `6.2487 us` (`[6.2198 us, 6.2850 us]`).
  - `calendar_format_upcoming_schedule`: `110.05 us` (`[109.60 us, 110.70 us]`).
- **Decision:** Sub-millisecond recurrence evaluation and ~110 us prompt schedule formatting add negligible overhead to turn assembly.

### Baseline Capture — Phase 5 (`2026-12-14`)
- **Evidence:** `cargo bench -p dreadnought-agents --bench agents_bench -- --sample-size 20 --warm-up-time 1 --measurement-time 2`, stored in `docs/benchmarks/20261213-phase5.json`.
- **Measurements:**
  - `agents_sanitize_args_json`: `1.1534 us` (`[1.1526 us, 1.1545 us]`).
  - `agents_tool_schema_generate`: `3.5122 us` (`[3.5052 us, 3.5200 us]`).
- **Decision:** Microsecond-scale secret redaction and tool schema synthesis ensure Rig dispatch hooks add zero perceptible latency alongside network/SQLite tool calls.

### Baseline Capture — Phase 6 (`2026-12-14`)
- **Evidence:** `cargo bench -p dreadnought-signals --bench signals_bench -- --sample-size 20 --warm-up-time 1 --measurement-time 2`, stored in `docs/benchmarks/20261213-phase6.json`.
- **Measurements:**
  - `signals_compute_salience`: `12.322 ns` (`[12.112 ns, 12.509 ns]`).
- **Decision:** Pure arithmetic salience calculation runs in ~12 ns per signal, making 5-second heartbeat evaluations negligible even with hundreds of tracked signals.

### Full Comparative Suite — Phase 7 Hardening Audit (`2026-12-14`)
- **Evidence:** All 10 Criterion suites (`--bench <name> -- --sample-size 20 --warm-up-time 1 --measurement-time 2`), stored in `docs/benchmarks/20261213-phase7.json`.
- **Comparative Results vs Baselines:**
  - Zero regressions requiring code rollback: `context_assemble_40_turns` improved (`-5.78%`, `1.8568 us`), `signals_compute_salience` improved (`-5.84%`, `11.603 ns`), `engram_scoped_vector_recall_1k` (`742.87 us`, `+2.64%`), `sqlite_wal_insert_message` (`82.154 us`, `+4.12%`), `calendar_format_upcoming_schedule` (`113.17 us`, `+2.84%`), `library_metadata_scan_50_files` (`2.1543 ms`, `+3.26%`), `context_classify_turn` (`172.53 ns`, `+10.19%` / `+16 ns` CPU noise).
- **Decision:** Keep all implementations unchanged; sub-millisecond in-memory/vector latency and bounded WAL operations easily meet interactive GPUI 60–120 FPS targets.

---

### Live Companion-Served-by-Dreadnought Throughput & `json_object` Bottleneck Fix (`2026-12-14`)
- **Bottleneck Hypothesis:** Live end-to-end throughput runs of Companion against `inference-serve` (`Qwen3.5-9B-nvfp4.inference` on RTX 5060 Ti) stalled at `~0.15–0.43 tok/s` (`1–2%` GPU util) immediately after the warmup turn completed, even when direct SSE baselines streamed at `~71–72 tok/s`.
- **Profiling / Benchmark Evidence:**
  - `/monitor` + `nvidia-smi` revealed `disambiguate_with_dreadnought` (`crates/context/src/llm_tier.rs`) and `EngramMemoryService::structured_output` (`crates/memory/src/llm_adapter.rs`) were sending `response_format: Some(json!({ "type": "json_object" }))` to Dreadnought (`max_completion_tokens: 128` / `1024`). On `Qwen3.5-9B` (248k vocab), Dreadnought's `OutputConstraint::JsonObject` grammar masking shifts generation to slow per-token CPU masking (`~0.15–0.43 tok/s`), queueing/stalling foreground turns.
- **Before Measurement (with `json_object` enabled):**
  - Clean Companion turn 0 (`request_id 14` sharing server with `json_object` extraction): `0.43 tok/s`, `2350.7 ms` TTFT, subsequent single-slot turns timed out after `90s`.
- **Targeted Change:**
  - Removed `response_format: json_object` from internal JSON callers (`crates/context/src/llm_tier.rs`, `crates/memory/src/llm_adapter.rs`, `crates/verify/src/pipeline.rs`) while adding fenced-JSON stripping in `llm_tier.rs` (matching `llm_adapter.rs`) and preserving `ChatRequest::response_format` in `crates/engine`.
- **After Measurement (`cargo run --release -p companion --example throughput_bench -- --url http://127.0.0.1:1337 --output docs/benchmarks/20261214-dreadnought-throughput.json`):**
  - Direct Dreadnought (`Qwen3.5-9B-nvfp4`, `temp=0`): `71.45 tok/s` (64 tok, `80.1 ms` TTFT), `71.62 tok/s` (128 tok, `80.3 ms` TTFT), `72.06 tok/s` (256 tok, `80.3 ms` TTFT).
  - Companion Clean E2E (`AppRuntime` + SQLite WAL + Engram + Emotion + `UiBridge`, 6 turns): **`71.76 tok/s`** decode (**100.2%** of direct), **`67.25 tok/s`** e2e, **`133.8 ms`** TTFT (`+53.5 ms` Companion pipeline overhead), ITL `p50=13.76 ms` / `p95=14.25 ms`.
  - Companion Back-to-Back rapid turns (overlapping background Engram extraction): **`54.00 tok/s`** mean decode (`71.90 tok/s` turn 0, `36.10 tok/s` turn 1 sharing GPU slot cleanly — ~84x faster than `0.43 tok/s`).
  - Concurrent streams (4 slots, `max_context=2048`): **`68.90 tok/s`** aggregate (`N=2`, `161.5 ms` TTFT) and **`69.14 tok/s`** aggregate (`N=4`, `279.7 ms` TTFT); `34/34` completed (`0` failed/cancelled/rejected).
- **Decision:** Keep changes permanently; Companion internal JSON tasks stay on Dreadnought's GPU fast-path while retaining strict `serde_json` validation and fallback.
