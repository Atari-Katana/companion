# Companion Evaluation Framework

Standalone test instrument for evaluating Companion's Conversation, Memory, Chain of Verification (CoVe), Emotional State, Context Assembly, and Cross-System Integration capabilities without launching the GPUI desktop UI or mutating production user data.

## Prerequisites
- Rust toolchain (`cargo build -p companion-eval-bridge`)
- Python 3.11+ with `PyYAML`, `jsonschema`, `pytest` (`pip install -r evaluation/requirements.txt`)
- For Mode B (`live`): a running OpenAI-compatible Dreadnought server (`inference-serve`)

## Quick Start
```bash
# Build headless Rust bridge (zero production changes)
cargo build -p companion-eval-bridge

# List all scenarios
python3 evaluation/run.py --list

# Run full Mode A (Deterministic) across all 120 scenarios
python3 evaluation/run.py --all --mode deterministic --report html,json,markdown

# Run a single capability suite or scenario
python3 evaluation/run.py --suite memory --mode deterministic
python3 evaluation/run.py --scenario COVE-001 --mode deterministic

# Run Mode B (Live Companion against inference-serve)
python3 evaluation/run.py --all --mode live --live-url http://127.0.0.1:13379

# Run Mode C (Bounded Stress & Endurance)
python3 evaluation/run.py --all --mode stress

# Print prioritized worklist or compare runs
python3 evaluation/run.py --worklist <run-id>
python3 evaluation/run.py --compare <run-id-1> <run-id-2>

# Run harness self-tests
pytest evaluation/tests
```

## Isolation & Safety
Every scenario creates a dedicated `tempfile.TemporaryDirectory()` for SQLite (`companion.db`), `library/`, and `fonts/`. Production `~/.local/share/companion` is never accessed. Generated results under `evaluation/results/` are git-ignored.

## Score Interpretation
Each capability score is `weighted_pass_points / weighted_executed_points * 100` (`critical=5, high=3, medium=2, low=1`). `SKIPPED`, `BLOCKED`, and `INCONCLUSIVE` assertions are excluded from the denominator. Capabilities with `< 3` executed assertions or `< 40%` coverage are labeled `INSUFFICIENT EVIDENCE`. Exit code `1` indicates one or more failed assertions.
