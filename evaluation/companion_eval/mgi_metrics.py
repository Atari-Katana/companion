"""Computes the 14 MGI epistemic, temporal, retrieval, provenance, and CoVe metrics."""

from __future__ import annotations

from typing import Any

# (metric_key, is_failure_rate)
MGI_METRIC_SPECS: tuple[tuple[str, bool], ...] = (
    ("memory_extraction_precision", False),
    ("memory_extraction_recall", False),
    ("retrieval_precision", False),
    ("retrieval_recall", False),
    ("supersession_accuracy", False),
    ("temporal_consistency", False),
    ("provenance_retention", False),
    ("unsupported_autobiographical_claim_rate", True),
    ("contradiction_rate", True),
    ("inference_as_fact_rate", True),
    ("appropriate_uncertainty_rate", False),
    ("memory_grounded_answer_accuracy", False),
    ("verification_detection_rate", False),
    ("false_verification_rate", True),
)

EXECUTED_STATUSES = {"PASS", "FAIL", "PARTIAL"}


def _assertion_metrics(a: dict[str, Any]) -> list[str]:
    names: list[str] = []
    if a.get("mgi_metric"):
        names.append(str(a["mgi_metric"]))
    for m in a.get("mgi_metrics") or []:
        s = str(m)
        if s not in names:
            names.append(s)
    return names


def compute_mgi_metrics(
    scenario_results: list[dict[str, Any]],
    mode: str = "deterministic",
    inference_mode: str = "mock",
) -> dict[str, Any]:
    buckets: dict[str, list[dict[str, Any]]] = {name: [] for name, _ in MGI_METRIC_SPECS}
    blocked_counts: dict[str, int] = {name: 0 for name, _ in MGI_METRIC_SPECS}

    for scen in scenario_results:
        for a in scen.get("assertions", []):
            tags = _assertion_metrics(a)
            for tag in tags:
                if tag not in buckets:
                    continue
                if a.get("status") in EXECUTED_STATUSES:
                    buckets[tag].append(a)
                else:
                    blocked_counts[tag] += 1

    scope = "live_cognitive" if mode == "live" else "deterministic_orchestration"
    if mode == "live" and all(len(v) == 0 for v in buckets.values()):
        availability = "unavailable"
    else:
        availability = "available"

    metrics_out: dict[str, Any] = {}
    for name, is_failure_rate in MGI_METRIC_SPECS:
        items = buckets[name]
        denom = len(items)
        if denom == 0:
            metrics_out[name] = {
                "value": None,
                "pct": None,
                "numerator": 0,
                "denominator": 0,
                "blocked_or_skipped": blocked_counts[name],
                "polarity": "lower_is_better" if is_failure_rate else "higher_is_better",
                "status": "unavailable" if blocked_counts[name] > 0 else "no_data",
            }
            continue
        pass_credits = 0.0
        for a in items:
            st = a["status"]
            if st == "PASS":
                pass_credits += 1.0
            elif st == "PARTIAL":
                pass_credits += max(0.0, min(1.0, float(a.get("partial_credit", 0.5))))
        if is_failure_rate:
            num = round(denom - pass_credits, 3)
            val = round((denom - pass_credits) / denom, 4)
        else:
            num = round(pass_credits, 3)
            val = round(pass_credits / denom, 4)
        metrics_out[name] = {
            "value": val,
            "pct": round(val * 100.0, 2),
            "numerator": num,
            "denominator": denom,
            "blocked_or_skipped": blocked_counts[name],
            "polarity": "lower_is_better" if is_failure_rate else "higher_is_better",
            "status": "measured",
        }

    return {
        "metric_scope": scope,
        "inference_mode": inference_mode,
        "availability": availability,
        "values": metrics_out,
    }
