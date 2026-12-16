# Test Strategy (Engineering Mirror)

See [../TEST_STRATEGY.md](../TEST_STRATEGY.md) for the full methodology, Modes A/B/C definitions, assertion weights, scoring formulas, and 120-scenario target breakdown.

Key invariants enforced in the Python + Rust harness:
1. Production user directories are never read or mutated (`AppConfig` paths explicitly set per-run inside `tempfile.TemporaryDirectory`).
2. `mock_dreadnought.py` Mode A/C captures exact outbound HTTP `/v1/chat/completions` bodies so prompt structure, context ordering, memory injection, emotional prose injection, and CoV blind Step 3 draft exclusion are audited directly.
3. Mode B Live connects to real `inference-serve` through a non-mutating pass-through proxy (`mode="live_proxy"`) or direct URL, recording `engine_mode="live"`, real model metadata, and real inference latencies without fallback to mocks.
4. Any assertion that fails inside Companion subsystems is faithfully emitted to `DEFECT_REGISTER.md` and `WORKLIST.md` rather than masked by production hacks.
