"""Top-level evaluation orchestrator for Modes A, B, C, comparisons, and worklists."""

from __future__ import annotations

import json
import os
import platform
import subprocess
import sys
import time
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import yaml

from .executors import run_scenario
from .persistence import enforce_retention, save_json, validate_report_json
from .reporting import build_defects_and_worklist, render_reports
from .scenarios import load_scenarios
from .scoring import compute_capability_scores, compute_domain_metrics, summarize_overall


def _git_info(repo_root: Path) -> tuple[str, str, bool]:
    def _run(args: list[str]) -> str:
        res = subprocess.run(["git", "-C", str(repo_root), *args], capture_output=True, text=True, check=False)
        return res.stdout.strip()

    commit = _run(["rev-parse", "HEAD"]) or "unknown"
    branch = _run(["rev-parse", "--abbrev-ref", "HEAD"]) or "unknown"
    dirty = bool(_run(["status", "--short"]))
    return commit, branch, dirty


def _rust_version() -> str:
    res = subprocess.run(["rustc", "--version"], capture_output=True, text=True, check=False)
    return res.stdout.strip() or "unknown"


def probe_live_server(base_url: str, timeout: float = 5.0) -> tuple[bool, str | None, str]:
    try:
        req = urllib.request.Request(base_url.rstrip("/") + "/v1/models", method="GET")
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            data = json.loads(raw)
            models = data.get("data") or []
            mid = models[0].get("id") if models else None
            return True, mid, "healthy"
    except Exception as exc:  # noqa: BLE001
        return False, None, str(exc)


def execute_evaluation(
    eval_root: Path,
    mode: str = "deterministic",
    suite: str | None = None,
    scenario_id: str | None = None,
    formats: set[str] | None = None,
    live_url: str | None = None,
    live_model: str | None = None,
    timeout_override: float | None = None,
    results_root: Path | None = None,
) -> dict[str, Any]:
    repo_root = eval_root.parent
    cfg = yaml.safe_load((eval_root / "config" / "default.yaml").read_text(encoding="utf-8"))
    profiles = yaml.safe_load((eval_root / "config" / "evaluation_profiles.yaml").read_text(encoding="utf-8"))["profiles"]
    prof = profiles[mode]

    formats = formats or {"markdown", "html", "json"}
    results_dir = results_root or (eval_root / "results")
    enforce_retention(results_dir, int(cfg.get("retention", {}).get("keep_last_runs", 25)))

    run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ") + f"_{mode}"
    run_dir = results_dir / run_id
    evidence_dir = run_dir / "evidence"
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "logs").mkdir(parents=True, exist_ok=True)

    scenarios = load_scenarios(
        eval_root / "scenarios",
        eval_root / "schemas" / "scenario.schema.json",
        suite=suite,
        scenario_id=scenario_id,
        mode=None,
    )

    bridge_bin = (eval_root / cfg["bridge_binary"]).resolve()
    timeout_secs = float(timeout_override or prof["timeout_secs"])
    effective_live_url: str | None = None
    discovered_model = live_model
    backend_label = "mock-dreadnought-http"
    if mode == "live":
        target_url = live_url or prof["live_base_url"]
        ok, mid, msg = probe_live_server(target_url)
        if ok:
            effective_live_url = target_url
            discovered_model = live_model or mid
            backend_label = f"live-dreadnought ({target_url})"
        else:
            backend_label = f"live-unavailable ({target_url}: {msg})"

    t0 = time.time()
    results = [
        run_scenario(
            scen,
            mode=mode,
            bridge_bin=bridge_bin,
            build_cmd=cfg["bridge_build_cmd"],
            repo_root=repo_root,
            timeout_secs=timeout_secs,
            live_base_url=effective_live_url,
            live_model_id=discovered_model,
            evidence_dir=evidence_dir,
        )
        for scen in scenarios
    ]
    duration = round(time.time() - t0, 3)

    weights = cfg.get("scoring", {}).get("weights")
    cap_scores = compute_capability_scores(
        results,
        weights=weights,
        min_executed_assertions=int(cfg["scoring"]["min_executed_assertions"]),
        min_executed_coverage_pct=float(cfg["scoring"]["min_executed_coverage_pct"]),
    )
    summary = summarize_overall(results, cap_scores)
    defects, worklist = build_defects_and_worklist(results, mode=mode)

    commit, branch, dirty = _git_info(repo_root)
    env_info = {
        "git_commit": commit,
        "git_branch": branch,
        "git_dirty": dirty,
        "python_version": sys.version.split()[0],
        "rust_version": _rust_version(),
        "os_info": f"{platform.system()} {platform.release()} ({platform.machine()})",
        "inference_backend": backend_label,
        "model_id": discovered_model or "mock-dreadnought-qwen3.5",
        "profile": prof,
    }
    report = {
        "run_id": run_id,
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "mode": mode,
        "inference_mode": prof["inference_mode"],
        "duration_secs": duration,
        "environment": env_info,
        "summary": summary,
        "capability_scores": cap_scores,
        "metrics": compute_domain_metrics(results, cap_scores, mode=mode, inference_mode=prof["inference_mode"]),
        "scenarios": results,
        "defects": defects,
        "worklist": worklist,
    }

    save_json(run_dir / "environment.json", env_info)
    save_json(run_dir / "scenario-results.json", results)
    save_json(run_dir / "report.json", report)
    validate_report_json(report, eval_root / "schemas" / "report.schema.json")
    render_reports(report, run_dir, formats)
    return {"run_id": run_id, "run_dir": str(run_dir), "report": report}


def compare_runs(results_dir: Path, run_a: str, run_b: str) -> dict[str, Any]:
    ra = json.loads((results_dir / run_a / "report.json").read_text(encoding="utf-8"))
    rb = json.loads((results_dir / run_b / "report.json").read_text(encoding="utf-8"))
    ma = {s["id"]: s["status"] for s in ra["scenarios"]}
    mb = {s["id"]: s["status"] for s in rb["scenarios"]}
    diffs = [
        {"scenario_id": sid, "before": ma.get(sid), "after": mb.get(sid)}
        for sid in sorted(set(ma) | set(mb))
        if ma.get(sid) != mb.get(sid)
    ]
    return {"run_a": run_a, "run_b": run_b, "changed_scenarios": diffs}
