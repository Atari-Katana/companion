# Residual Risk Register (Post-Wave 5 Certification)

- **Audited Integrated Baseline:** `main` (`97592b0` + Wave 5 final documentation commit) vs original `8b60b5a`
- **Certification Outcome:** `CERTIFIED WITH DOCUMENTED LIMITATIONS` (`engineering/reports/final-report.md`)
- **Actionable Issues Resolved:** `34 / 34` (`ISS-001`..`ISS-034`, `0` open, `0` blocked, `0` deferred)

## 1. Documented Verification & Environment Limitations
1. **Unavailable Host Tooling (`capability-report.md`):** `cargo-llvm-cov` / `tarpaulin`, `cargo-mutants`, `cargo-audit`, `cargo-deny`, and `perf` are not installed on this host. Compensated via 14 manual reversible mutation spot-checks across Waves 1–5 (all killed and SHA-256 reverted), 10-crate Criterion micro-benchmarks, `--smoke-headless` resource timings, and `Cargo.lock` / `cargo tree` dependency inspection. No code coverage % or advisory CVE pass is claimed without those tools.
2. **Offline Dreadnought GPU Inference:** Live end-to-end streaming, tool-calling, and Chain-of-Verification against a live remote `Qwen3.5-9B-nvfp4` server were not exercised during this offline run; transport, SSE framing, CoV pipeline, and rig agent loop were verified against local Axum mock/contract servers.
3. **Headless GPUI Verification Only:** Interactive X11/Wayland pointer clicks, IME preedit events from a live display server, and font visual kerning were not driven on a physical compositor display during CI; GPUI behavior was verified via `#[gpui::test]` headless contexts, `apply_ui_event`, and `TextBuffer` / `markdown` / `typography` unit tests.
4. **Empty Verification Subdirectories (`fuzzing/`, `soak-tests/`):** `engineering/verification/fuzzing/` and `engineering/verification/soak-tests/` contain zero artifacts (`cargo-fuzz` and multi-hour sustained soak harnesses were out of offline scope; targeted boundary, panic, and contention tests were executed instead).

## 2. Low-Severity Non-Blocking Backlog Items (Zero Functional Defect)
- **Dependency Hygiene (`dependency-audit.md`):** Root `Cargo.toml:70` declares unused `unicode-segmentation = "1.12"` (left unremoved to obey V6 §19 dependency-change freeze), `crates/agents/Cargo.toml:9` specifies `bytes = "1"` inline, and `gpui =0.2.2 -> stacksafe-macro -> proc-macro-error2 v2.0.1` emits a Cargo future-incompatibility notice.
- **SQLite Lock Poisoning `.expect(...)` (`persona`, `library`):** `crates/persona/src/{manager.rs,manager_conv.rs}` and `crates/library/src/scanner.rs` use `.expect(...)` on internal in-memory `RwLock`/`Mutex` locks (no I/O held inside locks; only unreachable post-panic poisoning could trigger).
- **Command Loop Ordering (`crates/app/src/runtime.rs:294`):** `RefreshEngine` awaits HTTP `/health` inline in the UI command loop (up to `connect_timeout_secs`), causing transient head-of-line delay for subsequent UI commands until probe completion without deadlocking.
- **Legacy Repo Helpers (`crates/storage/src/repo_beacons.rs:204, 300`):** Unscoped `find_open_by_dedup_key` and `last_terminal_timestamp` remain public for `repro_wave3_beacons.rs` compatibility while production code uses `*_for_scope_*`.
