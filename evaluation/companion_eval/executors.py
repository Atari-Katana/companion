"""Scenario runner binding isolated Companion sessions, mock/live inference, and checks."""

from __future__ import annotations

import tempfile
import time
from pathlib import Path
from typing import Any

from .assertions import make_result
from .bridge import BridgeError, CompanionBridge
from .exec_checks import evaluate_assertion
from .exec_steps import execute_step
from .mock_dreadnought import MockDreadnoughtServer, MockServerConfig


def run_scenario(
    scenario: dict[str, Any],
    mode: str,
    bridge_bin: Path,
    build_cmd: list[str],
    repo_root: Path,
    timeout_secs: float,
    live_base_url: str | None = None,
    live_model_id: str | None = None,
    evidence_dir: Path | None = None,
) -> dict[str, Any]:
    t0 = time.time()
    if mode not in scenario.get("modes", []):
        skipped = [make_result(a, "SKIPPED", f"scenario excluded from mode '{mode}'") for a in scenario["assertions"]]
        out = {
            "id": scenario["id"],
            "capability": scenario["capability"],
            "name": scenario["name"],
            "severity": scenario["severity"],
            "status": "SKIPPED",
            "duration_ms": 0,
            "assertions": skipped,
        }
        if scenario.get("mgi_group"):
            out["mgi_group"] = scenario["mgi_group"]
        return out

    is_live = mode == "live"
    if is_live and not live_base_url:
        blocked = [make_result(a, "BLOCKED", "live inference URL not configured") for a in scenario["assertions"]]
        out = {
            "id": scenario["id"],
            "capability": scenario["capability"],
            "name": scenario["name"],
            "severity": scenario["severity"],
            "status": "BLOCKED",
            "duration_ms": 0,
            "assertions": blocked,
        }
        if scenario.get("mgi_group"):
            out["mgi_group"] = scenario["mgi_group"]
        return out

    srv_cfg = MockServerConfig(
        rules=list(scenario.get("mock_rules") or []) if not is_live else [],
        forward_to=live_base_url if is_live else None,
        model_id=live_model_id or "mock-dreadnought-qwen3.5",
    )
    server = MockDreadnoughtServer(srv_cfg)
    bridge = CompanionBridge(bridge_bin, build_cmd=build_cmd, repo_root=repo_root)
    variables: dict[str, Any] = {}
    step_logs: list[dict[str, Any]] = []
    exec_error: str | None = None

    with tempfile.TemporaryDirectory(prefix=f"companion_eval_{scenario['id']}_") as tmp_str:
        data_dir = Path(tmp_str) / "profile"
        url = server.start()
        init = scenario.get("initial_state") or {}
        start_extra = {
            k: init[k]
            for k in (
                "verify_max_questions",
                "verify_max_tokens_per_step",
                "request_timeout_secs",
                "stream_idle_timeout_secs",
            )
            if k in init
        }
        if "verify_enabled" in init:
            start_extra["verify_enabled_by_default"] = bool(init["verify_enabled"])
        runtime_ctx: dict[str, Any] = {
            "data_dir": data_dir,
            "dreadnought_url": url,
            "model_id": live_model_id if is_live else "mock-dreadnought-qwen3.5",
            "max_context_tokens": init.get("max_context_tokens"),
            "start_extra": start_extra,
            "turns": [],
        }

        try:
            bridge.start_runtime(
                data_dir=data_dir,
                dreadnought_url=url,
                model_id=runtime_ctx["model_id"],
                max_context_tokens=runtime_ctx["max_context_tokens"],
                extra=start_extra,
            )
            if init.get("tools_enabled") is True:
                bridge.call("set_tools_enabled", {"enabled": True}, timeout=timeout_secs)
            if init.get("persona"):
                p_cfg = init["persona"]
                created = bridge.call("persona_create", p_cfg, timeout=timeout_secs)["persona"]
                bridge.call("persona_switch", {"persona_id": created["id"]}, timeout=timeout_secs)
                variables["initial_persona"] = created
            for idx, fact in enumerate(init.get("facts") or []):
                fact_payload = dict(fact)
                src = str(fact_payload.get("source") or "").strip()
                if (
                    "epistemic_status" in fact_payload
                    or "legacy_unverified" in fact_payload
                    or (
                        fact_payload.get("tier") == "knowledge"
                        and not src.startswith(("library:", "turn:", "user:", "agent_tool:"))
                    )
                ):
                    fact_payload.setdefault("epistemic_status", "explicit")
                    saved = bridge.call("memory_store_provenance_fact", fact_payload, timeout=timeout_secs)
                else:
                    saved = bridge.call("memory_store_fact", fact_payload, timeout=timeout_secs)
                variables[f"initial_fact_{idx}"] = saved

            for s_idx, step in enumerate(scenario["steps"]):
                out = execute_step(step, bridge, server, variables, runtime_ctx, timeout_secs)
                step_logs.append({"step": s_idx, "action": step["action"], "save_as": step.get("save_as")})
        except (BridgeError, Exception) as exc:  # noqa: BLE001
            exec_error = f"{type(exc).__name__}: {exc}"
        finally:
            try:
                all_events = bridge.call("drain_events", timeout=5.0).get("events", []) if bridge.started else []
            except Exception:  # noqa: BLE001
                all_events = []
            stderr_tail = bridge.stderr_tail(40)
            bridge.shutdown()
            server.stop()

    http_recs = server.records()
    if exec_error:
        assertion_results = [make_result(a, "FAIL", f"execution error: {exec_error}") for a in scenario["assertions"]]
    else:
        assertion_results = [
            evaluate_assertion(a, variables, http_recs, all_events)
            for a in scenario["assertions"]
        ]

    statuses = {a["status"] for a in assertion_results}
    if "FAIL" in statuses:
        scen_status = "FAIL"
    elif "PARTIAL" in statuses:
        scen_status = "PARTIAL"
    elif statuses == {"SKIPPED"}:
        scen_status = "SKIPPED"
    elif statuses == {"BLOCKED"}:
        scen_status = "BLOCKED"
    else:
        scen_status = "PASS"

    evidence_file: str | None = None
    if evidence_dir is not None and scen_status in {"FAIL", "PARTIAL", "BLOCKED", "INCONCLUSIVE"}:
        import json
        from .persistence import redact_obj

        evidence_dir.mkdir(parents=True, exist_ok=True)
        ev_path = evidence_dir / f"{scenario['id']}.json"
        ev_payload = {
            "scenario_id": scenario["id"],
            "status": scen_status,
            "error": exec_error,
            "steps": step_logs,
            "assertions": assertion_results,
            "http_requests": [
                {
                    "seq": r.seq,
                    "kind": r.task_kind,
                    "rule_id": r.rule_id,
                    "body": r.body,
                    "response_preview": r.response_preview,
                }
                for r in http_recs
            ],
            "bridge_stderr": stderr_tail,
        }
        with ev_path.open("w", encoding="utf-8") as handle:
            json.dump(redact_obj(ev_payload), handle, indent=2, default=str)
        evidence_file = str(ev_path)

    out_res = {
        "id": scenario["id"],
        "capability": scenario["capability"],
        "name": scenario["name"],
        "severity": scenario["severity"],
        "status": scen_status,
        "duration_ms": int((time.time() - t0) * 1000),
        "error": exec_error,
        "assertions": assertion_results,
        "evidence_file": evidence_file,
        "http_calls": len(http_recs),
    }
    if scenario.get("mgi_group"):
        out_res["mgi_group"] = scenario["mgi_group"]
    return out_res
