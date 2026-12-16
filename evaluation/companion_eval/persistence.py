"""Credential redaction and structured evaluation artifact persistence."""

from __future__ import annotations

import json
import re
from pathlib import Path
from typing import Any

import jsonschema

DEFAULT_REDACT_PATTERNS = [
    re.compile(r"Bearer\s+[A-Za-z0-9\-._~+/]+=*"),
    re.compile(r"sk-[A-Za-z0-9]{16,}"),
    re.compile(r"(api_key\s*[:=]\s*['\"])([^'\"]+)(['\"])"),
]


def redact_text(value: str, patterns: list[re.Pattern[str]] | None = None) -> str:
    out = value
    for pat in patterns or DEFAULT_REDACT_PATTERNS:
        out = pat.sub("[REDACTED]", out)
    return out


def redact_obj(obj: Any) -> Any:
    if isinstance(obj, str):
        return redact_text(obj)
    if isinstance(obj, list):
        return [redact_obj(x) for x in obj]
    if isinstance(obj, dict):
        redacted: dict[str, Any] = {}
        for k, v in obj.items():
            if k.lower() in {"api_key", "x-api-key", "authorization", "token", "secret"} and isinstance(v, str) and v:
                redacted[k] = "[REDACTED]"
            else:
                redacted[k] = redact_obj(v)
        return redacted
    return obj


def enforce_retention(results_root: Path, keep_last_runs: int) -> None:
    if keep_last_runs <= 0 or not results_root.exists():
        return
    runs = sorted([p for p in results_root.iterdir() if p.is_dir()], key=lambda p: p.name)
    excess = len(runs) - keep_last_runs
    for old_dir in runs[: max(0, excess)]:
        for sub in sorted(old_dir.rglob("*"), reverse=True):
            if sub.is_file() or sub.is_symlink():
                sub.unlink()
            elif sub.is_dir():
                sub.rmdir()
        old_dir.rmdir()


def save_json(path: Path, data: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as handle:
        json.dump(redact_obj(data), handle, indent=2, default=str)


def validate_report_json(report: dict[str, Any], schema_path: Path) -> None:
    with schema_path.open("r", encoding="utf-8") as handle:
        schema = json.load(handle)
    jsonschema.validate(instance=report, schema=schema)
