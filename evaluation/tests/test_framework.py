"""Self-tests for the Companion Evaluation Framework itself."""

from __future__ import annotations

import json
import sys
from pathlib import Path

EVAL_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(EVAL_ROOT))

from companion_eval.mgi_metrics import MGI_METRIC_SPECS, compute_mgi_metrics
from companion_eval.mock_dreadnought import MockDreadnoughtServer, MockServerConfig
from companion_eval.persistence import redact_text, validate_report_json
from companion_eval.reporting import build_defects_and_worklist
from companion_eval.runner import compare_runs, execute_evaluation
from companion_eval.scenarios import load_scenarios
from companion_eval.scoring import compute_capability_scores


def test_scenario_corpus_meets_minimums_and_schema() -> None:
    scens = load_scenarios(EVAL_ROOT / "scenarios", EVAL_ROOT / "schemas" / "scenario.schema.json")
    counts: dict[str, int] = {}
    for s in scens:
        counts[s["capability"]] = counts.get(s["capability"], 0) + 1
    assert counts["conversation"] >= 20
    assert counts["memory"] >= 25
    assert counts["cove"] >= 20
    assert counts["emotional"] >= 20
    assert counts["context"] >= 20
    assert counts["integration"] >= 15
    assert counts["memory_grounding"] >= 30
    assert len(scens) >= 150


def test_scoring_weights_partial_and_insufficient_evidence() -> None:
    scen_results = [
        {
            "id": "MEM-901",
            "capability": "memory",
            "name": "partial & skipped check",
            "severity": "critical",
            "status": "PARTIAL",
            "assertions": [
                {"id": "a1", "weight": "critical", "status": "PASS", "details": "ok"},
                {"id": "a2", "weight": "high", "status": "PARTIAL", "partial_credit": 0.5, "details": "half"},
                {"id": "a3", "weight": "low", "status": "SKIPPED", "details": "skip"},
            ],
        },
        {
            "id": "COV-901",
            "capability": "cove",
            "name": "blocked check",
            "severity": "high",
            "status": "BLOCKED",
            "assertions": [
                {"id": "b1", "weight": "high", "status": "BLOCKED", "details": "blocked"},
                {"id": "b2", "weight": "medium", "status": "PASS", "details": "ok"},
            ],
        },
    ]
    scores = compute_capability_scores(scen_results, min_executed_assertions=2, min_executed_coverage_pct=40.0)
    # pass = 5.0 + 3.0*0.5 = 6.5; exec = 5.0 + 3.0 = 8.0 => 81.25%
    assert scores["memory"]["score"] == 81.25
    assert scores["memory"]["verdict"] == "PARTIAL"
    assert scores["cove"]["insufficient_evidence"] is True
    assert scores["cove"]["verdict"] == "INSUFFICIENT EVIDENCE"


def test_critical_failure_surfaces_even_above_threshold() -> None:
    scen_results = [
        {
            "id": "CONV-901",
            "capability": "conversation",
            "name": "one critical fail",
            "severity": "critical",
            "status": "FAIL",
            "assertions": [
                {"id": "c1", "weight": "critical", "status": "FAIL", "details": "leak"},
                {"id": "c2", "weight": "high", "status": "PASS", "details": "ok"},
                {"id": "c3", "weight": "high", "status": "PASS", "details": "ok"},
                {"id": "c4", "weight": "high", "status": "PASS", "details": "ok"},
                {"id": "c5", "weight": "high", "status": "PASS", "details": "ok"},
                {"id": "c6", "weight": "high", "status": "PASS", "details": "ok"},
            ],
        }
    ]
    scores = compute_capability_scores(scen_results)
    assert scores["conversation"]["verdict"] == "CRITICAL FAILURE"
    assert scores["conversation"]["critical_failure_count"] == 1


def test_redaction_strips_keys_and_bearer_tokens() -> None:
    raw = "Authorization: Bearer abc.def_123 and token sk-abcdefghijklmnopqrstuvwx"
    cleaned = redact_text(raw)
    assert "abc.def_123" not in cleaned
    assert "abcdefghijklmnopqrstuvwx" not in cleaned
    assert "[REDACTED]" in cleaned


def test_mock_server_records_and_matches_rules() -> None:
    srv = MockDreadnoughtServer(MockServerConfig(rules=[{"match": {"kind": "chat", "last_user_contains": "hello"}, "reply": "world"}]))
    url = srv.start()
    try:
        import urllib.request

        req = urllib.request.Request(
            f"{url}/v1/chat/completions",
            data=json.dumps({"model": "m", "messages": [{"role": "user", "content": "hello there"}], "stream": False}).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=5) as resp:
            body = json.loads(resp.read().decode("utf-8"))
        assert body["choices"][0]["message"]["content"] == "world"
        assert len(srv.records()) == 1
    finally:
        srv.stop()


def test_end_to_end_single_scenario_report_and_worklist(tmp_path: Path) -> None:
    out = execute_evaluation(
        eval_root=EVAL_ROOT,
        mode="deterministic",
        scenario_id="CONV-001",
        results_root=tmp_path,
    )
    run_dir = Path(out["run_dir"])
    assert (run_dir / "REPORT.md").exists()
    assert (run_dir / "REPORT.html").exists()
    assert (run_dir / "report.json").exists()
    assert (run_dir / "DEFECT_REGISTER.md").exists()
    assert (run_dir / "WORKLIST.md").exists()
    validate_report_json(out["report"], EVAL_ROOT / "schemas" / "report.schema.json")

    defects, wl = build_defects_and_worklist([
        {"id": "CONV-999", "capability": "conversation", "name": "Test bug", "severity": "critical", "status": "FAIL", "assertions": [{"id": "x", "status": "FAIL", "weight": "critical", "details": "contamination"}]},
    ])
    assert defects[0]["id"] == "EVAL-CONV-001"
    assert wl[0]["priority"] == "P1"

    diff = compare_runs(tmp_path, out["run_id"], out["run_id"])
    assert diff["changed_scenarios"] == []


def test_mgi_metrics_computation_and_live_unavailable_behavior(tmp_path: Path) -> None:
    sample = [
        {
            "id": "MGI-901",
            "capability": "memory_grounding",
            "status": "PASS",
            "assertions": [
                {"id": "a1", "weight": "critical", "status": "PASS", "mgi_metric": "memory_extraction_precision"},
                {"id": "a2", "weight": "high", "status": "FAIL", "mgi_metric": "unsupported_autobiographical_claim_rate"},
                {"id": "a3", "weight": "high", "status": "BLOCKED", "mgi_metric": "verification_detection_rate"},
            ],
        }
    ]
    det = compute_mgi_metrics(sample, mode="deterministic", inference_mode="mock")
    assert det["metric_scope"] == "deterministic_orchestration"
    assert len(det["values"]) == len(MGI_METRIC_SPECS) == 14
    assert det["values"]["memory_extraction_precision"]["value"] == 1.0
    assert det["values"]["unsupported_autobiographical_claim_rate"]["value"] == 1.0
    assert det["values"]["verification_detection_rate"]["value"] is None
    assert det["values"]["verification_detection_rate"]["status"] == "unavailable"

    live_out = execute_evaluation(
        eval_root=EVAL_ROOT,
        mode="live",
        scenario_id="MEM-006",
        live_url="http://127.0.0.1:9",
        results_root=tmp_path,
    )
    rep = live_out["report"]
    assert rep["summary"]["passed_assertions"] == 0
    assert rep["summary"]["blocked_assertions"] > 0
    assert "live-unavailable" in rep["environment"]["inference_backend"]
    assert rep["capability_scores"]["memory"]["verdict"] == "INSUFFICIENT EVIDENCE"
