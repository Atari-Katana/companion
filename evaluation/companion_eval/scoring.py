"""Transparent weighted scoring and capability metric calculations."""

from __future__ import annotations

from typing import Any

from .mgi_metrics import compute_mgi_metrics

DEFAULT_WEIGHTS: dict[str, int] = {
    "critical": 5,
    "high": 3,
    "medium": 2,
    "low": 1,
}

STATUS_VALUES = {"PASS", "FAIL", "PARTIAL", "SKIPPED", "BLOCKED", "INCONCLUSIVE"}
EXECUTED_STATUSES = {"PASS", "FAIL", "PARTIAL"}


def compute_capability_scores(
    scenario_results: list[dict[str, Any]],
    weights: dict[str, int] | None = None,
    min_executed_assertions: int = 3,
    min_executed_coverage_pct: float = 40.0,
) -> dict[str, dict[str, Any]]:
    w_map = weights or DEFAULT_WEIGHTS
    by_cap: dict[str, list[dict[str, Any]]] = {}
    for scen in scenario_results:
        cap = scen["capability"]
        by_cap.setdefault(cap, []).extend(scen.get("assertions", []))

    scores: dict[str, dict[str, Any]] = {}
    for cap, items in sorted(by_cap.items()):
        total = len(items)
        counts = {k: 0 for k in STATUS_VALUES}
        pass_pts = 0.0
        exec_pts = 0.0
        critical_failures: list[dict[str, Any]] = []
        high_failures: list[dict[str, Any]] = []
        for a in items:
            st = a["status"]
            counts[st] = counts.get(st, 0) + 1
            w = float(w_map.get(a.get("weight", "medium"), 2))
            if st in EXECUTED_STATUSES:
                exec_pts += w
                if st == "PASS":
                    pass_pts += w
                elif st == "PARTIAL":
                    frac = float(a.get("partial_credit", 0.5))
                    pass_pts += w * max(0.0, min(1.0, frac))
            if st == "FAIL":
                if a.get("weight") == "critical":
                    critical_failures.append(a)
                elif a.get("weight") == "high":
                    high_failures.append(a)

        executed = sum(counts[s] for s in EXECUTED_STATUSES)
        coverage_pct = (executed / total * 100.0) if total else 0.0
        insufficient = executed < min_executed_assertions or coverage_pct < min_executed_coverage_pct
        numeric_score = None if (exec_pts <= 0 or insufficient) else round((pass_pts / exec_pts) * 100.0, 2)
        if insufficient:
            verdict = "INSUFFICIENT EVIDENCE"
        elif critical_failures:
            verdict = "CRITICAL FAILURE"
        elif numeric_score is not None and numeric_score >= 90.0:
            verdict = "STRONG"
        elif numeric_score is not None and numeric_score >= 70.0:
            verdict = "PARTIAL"
        else:
            verdict = "DEFICIENT"

        scores[cap] = {
            "score": numeric_score,
            "verdict": verdict,
            "insufficient_evidence": insufficient,
            "weighted_pass_points": round(pass_pts, 3),
            "weighted_executed_points": round(exec_pts, 3),
            "total_assertions": total,
            "executed_assertions": executed,
            "coverage_pct": round(coverage_pct, 2),
            "counts": counts,
            "critical_failure_count": len(critical_failures),
            "high_failure_count": len(high_failures),
        }
    return scores


def summarize_overall(
    scenario_results: list[dict[str, Any]],
    capability_scores: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    counts = {k: 0 for k in STATUS_VALUES}
    critical_failures: list[dict[str, Any]] = []
    high_failures: list[dict[str, Any]] = []
    executed_scenarios = 0
    for scen in scenario_results:
        if scen.get("status") not in {"SKIPPED", "BLOCKED"}:
            executed_scenarios += 1
        for a in scen.get("assertions", []):
            st = a["status"]
            counts[st] = counts.get(st, 0) + 1
            if st == "FAIL":
                entry = {
                    "scenario_id": scen["id"],
                    "capability": scen["capability"],
                    "assertion_id": a["id"],
                    "weight": a["weight"],
                    "message": a.get("details", ""),
                }
                if a["weight"] == "critical":
                    critical_failures.append(entry)
                elif a["weight"] == "high":
                    high_failures.append(entry)

    total_assertions = sum(counts.values())
    executed_assertions = sum(counts[s] for s in EXECUTED_STATUSES)
    coverage_pct = round((executed_assertions / total_assertions * 100.0), 2) if total_assertions else 0.0
    return {
        "total_scenarios": len(scenario_results),
        "executed_scenarios": executed_scenarios,
        "total_assertions": total_assertions,
        "passed_assertions": counts["PASS"],
        "failed_assertions": counts["FAIL"],
        "partial_assertions": counts["PARTIAL"],
        "skipped_assertions": counts["SKIPPED"],
        "blocked_assertions": counts["BLOCKED"],
        "inconclusive_assertions": counts["INCONCLUSIVE"],
        "coverage_pct": coverage_pct,
        "critical_failures": critical_failures,
        "high_failures": high_failures,
        "capabilities_with_insufficient_evidence": [
            cap for cap, st in capability_scores.items() if st["insufficient_evidence"]
        ],
    }


def compute_domain_metrics(
    scenario_results: list[dict[str, Any]],
    capability_scores: dict[str, dict[str, Any]],
    mode: str = "deterministic",
    inference_mode: str = "mock",
) -> dict[str, Any]:
    mem_expected_found = 0
    mem_expected_total = 0
    mem_contamination_hits = 0
    for scen in scenario_results:
        for a in scen.get("assertions", []):
            m = a.get("metrics")
            if isinstance(m, dict) and "expected_total" in m:
                mem_expected_found += int(m.get("expected_found", 0))
                mem_expected_total += int(m.get("expected_total", 0))
                mem_contamination_hits += int(m.get("forbidden_hits", 0))

    domain: dict[str, Any] = {
        "total_http_calls": sum(int(r.get("http_calls", 0)) for r in scenario_results),
        "memory_expected_fact_recall": {
            "numerator": mem_expected_found,
            "denominator": mem_expected_total,
            "pct": round((mem_expected_found / mem_expected_total * 100.0), 2) if mem_expected_total else None,
        },
        "memory_contamination_hits": mem_contamination_hits,
    }
    for cap, cs in capability_scores.items():
        passed = cs["counts"]["PASS"]
        executed = cs["executed_assertions"]
        domain[f"{cap}_pass_rate"] = {
            "numerator": passed,
            "denominator": executed,
            "pct": round((passed / executed * 100.0), 2) if executed else None,
        }
    domain["mgi_metrics"] = compute_mgi_metrics(
        scenario_results,
        mode=mode,
        inference_mode=inference_mode,
    )
    return domain
