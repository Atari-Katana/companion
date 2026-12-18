#!/usr/bin/env python3
"""Command-line entry point for the Companion System Capability Evaluation Framework."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

EVAL_ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(EVAL_ROOT))

from companion_eval.runner import compare_runs, execute_evaluation  # noqa: E402
from companion_eval.scenarios import load_scenarios  # noqa: E402


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Companion Comprehensive System Capability Evaluation")
    p.add_argument("--list", action="store_true", help="List all validated scenarios and exit")
    p.add_argument("--mode", choices=["deterministic", "live", "stress"], default="deterministic")
    p.add_argument("--suite", choices=["conversation", "memory", "cove", "emotional", "context", "integration", "memory_grounding"])
    p.add_argument("--scenario", type=str, help="Run a single scenario ID (e.g. MEM-001)")
    p.add_argument("--all", action="store_true", help="Execute all matching scenarios")
    p.add_argument("--report", type=str, default="html,json,markdown", help="Comma-separated formats: html,json,markdown")
    p.add_argument("--live-url", type=str, default=None, help="Live Dreadnought base URL for --mode live")
    p.add_argument("--live-model", type=str, default=None, help="Override live model identifier")
    p.add_argument("--timeout", type=float, default=None, help="Per-scenario timeout override in seconds")
    p.add_argument("--results-dir", type=Path, default=None, help="Custom results output directory")
    p.add_argument("--compare", nargs=2, metavar=("RUN1", "RUN2"), help="Compare two saved run IDs")
    p.add_argument("--worklist", type=str, metavar="RUN_ID", help="Print prioritized WORKLIST.md for a saved run")
    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    results_dir = args.results_dir or (EVAL_ROOT / "results")

    if args.list:
        scens = load_scenarios(EVAL_ROOT / "scenarios", EVAL_ROOT / "schemas" / "scenario.schema.json")
        by_cap: dict[str, int] = {}
        for s in scens:
            by_cap[s["capability"]] = by_cap.get(s["capability"], 0) + 1
            print(f"{s['id']:8s} | {s['capability']:12s} | {s['severity']:8s} | {','.join(s['modes']):24s} | {s['name']}")
        print(f"\nTotal: {len(scens)} scenarios ({by_cap})")
        return 0

    if args.compare:
        diff = compare_runs(results_dir, args.compare[0], args.compare[1])
        print(json.dumps(diff, indent=2))
        return 0

    if args.worklist:
        wl_path = results_dir / args.worklist / "WORKLIST.md"
        if not wl_path.exists():
            print(f"error: worklist not found at {wl_path}", file=sys.stderr)
            return 2
        print(wl_path.read_text(encoding="utf-8"))
        return 0

    formats = {x.strip().lower() for x in args.report.split(",") if x.strip()}
    out = execute_evaluation(
        eval_root=EVAL_ROOT,
        mode=args.mode,
        suite=args.suite,
        scenario_id=args.scenario,
        formats=formats,
        live_url=args.live_url,
        live_model=args.live_model,
        timeout_override=args.timeout,
        results_root=results_dir,
    )
    rep = out["report"]
    s = rep["summary"]
    print(f"Run complete: {out['run_dir']}")
    print(f"Executed={s['executed_scenarios']}/{s['total_scenarios']} PASS={s['passed_assertions']} FAIL={s['failed_assertions']} BLOCKED={s['blocked_assertions']} SKIPPED={s['skipped_assertions']}")
    for cap, cs in rep["capability_scores"].items():
        print(f"  {cap:12s}: score={cs['score']} verdict={cs['verdict']} ({cs['executed_assertions']}/{cs['total_assertions']})")
    return 1 if (s["failed_assertions"] > 0 or len(s["critical_failures"]) > 0) else 0


if __name__ == "__main__":
    raise SystemExit(main())
