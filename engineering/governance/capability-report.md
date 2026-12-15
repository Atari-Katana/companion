# Operational Capability Report

- **Timestamp (UTC):** 2026-12-15T01:55:00Z
- **Repository:** `/home/davidjackson/companion` (branch `main`, baseline commit `8b60b5a`)
- **OS / Kernel:** Linux `BEATRICE 7.3.6-200.fc44.x86_64 #1 SMP PREEMPT_DYNAMIC`
- **Hardware:** 24-core Ryzen 9 5900X, 31 GiB RAM, NVIDIA GeForce RTX 5060 Ti (16311 MiB VRAM, driver `620.73.04`)
- **Rust Toolchain:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`

## Capability Matrix

| Capability | Status | Details / Limitations |
|---|---|---|
| Concurrent multi-agent contexts | Available | Subagents with independent context windows (`coding-specialist`, `programming-bug-expert`, `specialist-engineer`, `verification-engineer`, `certification-auditor`). |
| Isolated workspaces / Git worktrees | Available | `git worktree` and subagent `Workspace: "branch"/"share"` supported. |
| Automated build, lint, test, doc gates | Available | `./scripts/verify.sh` enforces 8 gates (`fmt`, `clippy -D warnings`, `--lib`, `--tests`, `rustdoc -D warnings`, `<=500` line limit, placeholder check, full build). |
| Benchmarking | Available | Criterion benchmarks across 10 workspace crates; `docs/benchmarks/20261213-phase7.json` baseline present. |
| Persistent engineering records | Available | `engineering/` directory on disk, tracked in Git (must obey `<=500` lines/file for `.md`). |
| Coverage (`cargo-llvm-cov` / `tarpaulin`) | Unavailable | Neither `cargo-llvm-cov` nor `cargo-tarpaulin` installed; coverage percentages will NOT be fabricated. |
| Automated mutation testing (`cargo-mutants`) | Unavailable | `cargo-mutants` not installed; manual targeted mutation spot-checks used instead and reverted cleanly. |
| Supply-chain scanners (`cargo-audit`/`cargo-deny`) | Unavailable | Not installed; dependency review performed via `Cargo.toml`/`Cargo.lock` inspection. |
| System profiler (`perf`) | Unavailable | `perf` binary not installed; Criterion timing and `/usr/bin/time` used instead. |
| Interactive desktop display GUI testing | Partial | `#[gpui::test]` headless GPUI test suite runs in CI; live Wayland/X11 user-click automation not run automatically in headless CI. |
