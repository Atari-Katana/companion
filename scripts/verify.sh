#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "[1/8] cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "[2/8] cargo clippy --workspace --all-targets --all-features -- -D warnings"
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo "[3/8] cargo test --workspace --lib"
cargo test --workspace --lib

echo "[4/8] cargo test --workspace --tests"
cargo test --workspace --tests

echo "[5/8] RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

echo "[6/8] File-size gate (<= 500 lines for .rs, .md, .toml, .sh)"
python3 - <<'PY'
import pathlib, sys

violations = []
exts = {".rs", ".md", ".toml", ".sh"}
skip_dirs = {"target", ".git"}

for p in sorted(pathlib.Path(".").rglob("*")):
    if not p.is_file():
        continue
    if any(part in skip_dirs for part in p.parts):
        continue
    if p.name == "Cargo.lock" or p.suffix not in exts:
        continue
    lines = sum(1 for _ in p.open("rb"))
    if lines > 500:
        violations.append((str(p), lines))

if violations:
    for path, count in violations:
        print(f"ERROR: {path} has {count} lines (limit 500)", file=sys.stderr)
    sys.exit(1)
print("File-size gate passed.")
PY

echo "[7/8] Placeholder gate (zero stubs/TODO/FIXME in production code)"
python3 - <<'PY'
import pathlib, re, sys

patterns = [
    re.compile(r"\btodo!\s*\("),
    re.compile(r"\bunimplemented!\s*\("),
    re.compile(r"\bTODO\b"),
    re.compile(r"\bFIXME\b"),
]
violations = []

for p in sorted(pathlib.Path("crates").glob("*/src/**/*.rs")):
    text = p.read_text(encoding="utf-8")
    # Strip trailing #[cfg(test)] module if present at module bottom
    prod_lines = []
    for idx, line in enumerate(text.splitlines(), 1):
        if line.strip().startswith("#[cfg(test)]"):
            break
        prod_lines.append((idx, line))
    for idx, line in prod_lines:
        for pat in patterns:
            if pat.search(line):
                violations.append((str(p), idx, line.strip()))

if violations:
    for path, idx, line in violations:
        print(f"ERROR: {path}:{idx} contains forbidden marker: {line}", file=sys.stderr)
    sys.exit(1)
print("Placeholder gate passed.")
PY

echo "[8/8] cargo build --workspace --all-targets"
cargo build --workspace --all-targets

echo "ALL 8 VERIFICATION GATES PASSED."
