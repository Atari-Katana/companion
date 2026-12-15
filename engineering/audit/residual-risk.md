# Residual Risk Register

- **Current Baseline State (`8b60b5a`):** 31 open defects across storage, persona, emotion, engine, agents, verify, memory, context, library, calendar, beacons, heartbeat, progress, app, and ui.
- **Tooling Limitations:** `cargo-llvm-cov`, `cargo-mutants`, `cargo-audit`, `cargo-deny`, and `perf` are unavailable on host; compensated via targeted regression tests, differential behavior checks, manual mutation spot-checks, and Criterion benchmarks.
- **Live Display Limitation:** Automated tests run headless (`#[gpui::test]`, `--smoke-headless`, Axum contract servers). Visual layout clipping and keyboard/focus behavior are inspected via GPUI layout primitives and unit/GPUI tests.
