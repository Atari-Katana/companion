"""Path resolution and assertion checks on evaluated Companion scenario state."""

from __future__ import annotations

import re
from typing import Any


def resolve_var_path(variables: dict[str, Any], expr: str) -> Any:
    """Resolves dotted/indexed paths like '$turn1.terminal_event.final_content'."""
    if not isinstance(expr, str) or not expr.startswith("$"):
        return expr
    parts = expr[1:].split(".")
    cur: Any = variables
    for part in parts:
        m = re.match(r"^([^\[\]]+)\[(-?\d+)\]$", part)
        if m:
            key, idx = m.group(1), int(m.group(2))
            if not isinstance(cur, dict) or key not in cur:
                return None
            seq = cur[key]
            if not isinstance(seq, list) or idx >= len(seq) or (-idx > len(seq)):
                return None
            cur = seq[idx]
        elif isinstance(cur, dict) and part in cur:
            cur = cur[part]
        elif isinstance(cur, list):
            try:
                cur = cur[int(part)]
            except (ValueError, IndexError):
                return None
        else:
            return None
    return cur


def interpolate_value(val: Any, variables: dict[str, Any]) -> Any:
    if isinstance(val, str):
        if val.startswith("$") and "." not in val and "[" not in val:
            return variables.get(val[1:], val)
        if val.startswith("$"):
            resolved = resolve_var_path(variables, val)
            return resolved if resolved is not None else val
        return re.sub(
            r"\$\{([A-Za-z0-9_.\[\]-]+)\}",
            lambda m: str(resolve_var_path(variables, "$" + m.group(1)) or ""),
            val,
        )
    if isinstance(val, list):
        return [interpolate_value(x, variables) for x in val]
    if isinstance(val, dict):
        return {k: interpolate_value(v, variables) for k, v in val.items()}
    return val


def make_result(
    assertion: dict[str, Any],
    status: str,
    details: str,
    partial_credit: float | None = None,
    metrics: dict[str, Any] | None = None,
) -> dict[str, Any]:
    out: dict[str, Any] = {
        "id": assertion["id"],
        "check": assertion["check"],
        "weight": assertion["weight"],
        "status": status,
        "details": details,
    }
    if partial_credit is not None:
        out["partial_credit"] = partial_credit
    if metrics:
        out["metrics"] = metrics
    if assertion.get("mgi_metric"):
        out["mgi_metric"] = assertion["mgi_metric"]
    if assertion.get("mgi_metrics"):
        out["mgi_metrics"] = list(assertion["mgi_metrics"])
    return out
