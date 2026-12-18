"""Defect register, prioritized engineering worklist, and Markdown/HTML/JSON report builders."""

from __future__ import annotations

import html
from pathlib import Path
from typing import Any

PRIORITY_RANK_MAP = {
    "contamination": (1, "Data corruption & cross-conversation contamination"),
    "conversation_critical": (2, "Critical conversation & turn-lifecycle failure"),
    "memory": (3, "Memory loss or incorrect retrieval"),
    "context": (4, "Context corruption or loss of important instructions"),
    "cove": (5, "Incorrect verification behavior"),
    "emotional": (6, "Emotional/persona state corruption"),
    "integration": (7, "Reliability & performance / cross-system integration"),
    "memory_grounding": (2, "Memory-to-Generation Integrity / epistemic grounding failure"),
    "other": (8, "Lower-severity quality or capability gap"),
}

SEV_ORDER = {"critical": 0, "high": 1, "medium": 2, "low": 3}
SUBSYSTEM_HINTS = {
    "conversation": "crates/app/src/{turn_coordinator,turn_lifecycle,turn_runner}.rs",
    "memory": "crates/memory/src/service.rs / crates/app/src/agent_runner.rs",
    "cove": "crates/verify/src/pipeline.rs / crates/app/src/verify_runner.rs",
    "emotional": "crates/emotion/src/{mapper,session,llm_appraisal}.rs / crates/persona",
    "context": "crates/context/src/{assembler,history,classifier}.rs",
    "integration": "crates/app/src/{turn_runner,agent_runner,runtime}.rs",
    "memory_grounding": "crates/{core,memory,context,verify,app} MGI pipeline",
}


def build_defects_and_worklist(
    scenario_results: list[dict[str, Any]],
    mode: str = "deterministic",
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    defects: list[dict[str, Any]] = []
    counters: dict[str, int] = {}
    for scen in scenario_results:
        failed = [a for a in scen.get("assertions", []) if a["status"] in {"FAIL", "PARTIAL"}]
        if not failed:
            continue
        cap = scen["capability"]
        tag = {
            "conversation": "CONV",
            "memory": "MEM",
            "cove": "COVE",
            "emotional": "EMO",
            "context": "CTX",
            "integration": "INT",
            "memory_grounding": "MGI",
        }.get(cap, "GEN")
        counters[tag] = counters.get(tag, 0) + 1
        did = f"EVAL-{tag}-{counters[tag]:03d}"
        worst_w = min((a["weight"] for a in failed), key=lambda w: SEV_ORDER.get(w, 9), default=scen["severity"])
        details = "; ".join(f"{a['id']} ({a['status']}): {a['details']}" for a in failed)
        defects.append({
            "id": did,
            "severity": worst_w.upper(),
            "capability": cap,
            "scenario_id": scen["id"],
            "title": scen["name"],
            "expected": f"All assertions in {scen['id']} ({scen['name']}) pass.",
            "actual": details[:400],
            "evidence_file": scen.get("evidence_file") or "N/A",
            "reproduction": f"python evaluation/run.py --scenario {scen['id']} --mode {mode}",
            "probable_subsystem": SUBSYSTEM_HINTS.get(cap, "UNKNOWN"),
            "confidence": "confirmed" if scen.get("status") == "FAIL" else "inconclusive",
        })

    worklist: list[dict[str, Any]] = []
    for idx, d in enumerate(sorted(defects, key=lambda x: _work_priority_key(x)), start=1):
        p_num, _label = _classify_priority(d)
        cap = d["capability"]
        worklist.append({
            "id": f"WORK-{idx:03d}",
            "priority": f"P{p_num}",
            "severity": d["severity"],
            "subsystem": d["probable_subsystem"],
            "defect_ids": [d["id"]],
            "observed_problem": f"{d['title']}: {d['actual']}",
            "expected_behavior": d["expected"],
            "evidence": d["evidence_file"],
            "reproduction": d["reproduction"],
            "proposed_investigation": f"Inspect {d['probable_subsystem']} against failing scenario {d['scenario_id']}.",
            "acceptance_criteria": f"Scenario {d['scenario_id']} passes with zero regressions in cargo & pytest.",
            "dependencies": "None",
            "regression_tests": f"evaluation/scenarios/{cap}/{d['scenario_id']}.yaml",
        })
    return defects, worklist


def _classify_priority(defect: dict[str, Any]) -> tuple[int, str]:
    txt = f"{defect['title']} {defect['actual']}".lower()
    if any(k in txt for k in ("contaminat", "leak", "overwrite", "stale")):
        return PRIORITY_RANK_MAP["contamination"]
    cap = defect["capability"]
    if cap == "conversation" and defect["severity"] == "CRITICAL":
        return PRIORITY_RANK_MAP["conversation_critical"]
    if cap in ("memory", "context", "cove", "emotional", "integration", "memory_grounding"):
        return PRIORITY_RANK_MAP[cap]
    return PRIORITY_RANK_MAP["other"]


def _work_priority_key(defect: dict[str, Any]) -> tuple[int, int, str]:
    p_num, _ = _classify_priority(defect)
    return (p_num, SEV_ORDER.get(defect["severity"].lower(), 9), defect["id"])


def render_reports(report: dict[str, Any], out_dir: Path, formats: set[str]) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    _write_bounded_md(out_dir / "SUMMARY.md", _build_summary_md(report))
    _write_bounded_md(out_dir / "DEFECT_REGISTER.md", _build_defects_md(report))
    _write_bounded_md(out_dir / "WORKLIST.md", _build_worklist_md(report))
    if "markdown" in formats:
        _write_bounded_md(out_dir / "REPORT.md", _build_report_md(report))
    if "html" in formats:
        (out_dir / "REPORT.html").write_text(_build_html(report), encoding="utf-8")


def _write_bounded_md(path: Path, lines: list[str], limit: int = 475) -> None:
    if len(lines) > limit:
        lines = lines[: limit - 2] + ["", f"... truncated at {limit} lines; see `report.json` / `REPORT.html` for full records."]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def _build_summary_md(report: dict[str, Any]) -> list[str]:
    s = report["summary"]
    lines = [
        f"# Evaluation Summary — `{report['run_id']}`",
        "",
        f"- **Mode:** `{report['mode']}` | **Inference:** `{report['inference_mode']}` | **Duration:** `{report['duration_secs']:.2f}s`",
        f"- **Git:** `{report['environment']['git_branch']}@{report['environment']['git_commit'][:8]}` (dirty={report['environment']['git_dirty']})",
        f"- **Backend / Model:** `{report['environment']['inference_backend']}` / `{report['environment'].get('model_id')}`",
        f"- **Scenarios:** {s['executed_scenarios']}/{s['total_scenarios']} executed | **Assertions:** {s['passed_assertions']}/{s['total_assertions']} PASS ({s['failed_assertions']} FAIL, {s['partial_assertions']} PARTIAL, {s['blocked_assertions']} BLOCKED, {s['skipped_assertions']} SKIPPED)",
        f"- **Critical Failures:** {len(s['critical_failures'])} | **High Failures:** {len(s['high_failures'])}",
        "",
        "## Capability Scores",
        "| Capability | Score | Verdict | Executed / Total | Coverage | Critical Fail |",
        "|---|---:|---|---|---:|---:|",
    ]
    for cap, cs in report["capability_scores"].items():
        sc = f"{cs['score']:.1f}%" if cs["score"] is not None else "N/A"
        lines.append(f"| {cap} | {sc} | {cs['verdict']} | {cs['executed_assertions']}/{cs['total_assertions']} | {cs['coverage_pct']:.1f}% | {cs['critical_failure_count']} |")
    mgi = (report.get("metrics") or {}).get("mgi_metrics")
    if isinstance(mgi, dict) and isinstance(mgi.get("values"), dict):
        vals = mgi["values"]
        if any(v.get("denominator", 0) > 0 or v.get("blocked_or_skipped", 0) > 0 for v in vals.values()):
            lines.extend([
                "",
                f"## MGI Metrics (`{mgi.get('metric_scope')}`, inference=`{mgi.get('inference_mode')}`, status=`{mgi.get('availability')}`)",
                "| Metric | Value | Fraction | Polarity | Status |",
                "|---|---:|---|---|---|",
            ])
            for mname, mv in vals.items():
                pct_str = f"{mv['pct']:.1f}%" if mv["pct"] is not None else "N/A"
                lines.append(f"| `{mname}` | {pct_str} | {mv['numerator']}/{mv['denominator']} | {mv['polarity']} | {mv['status']} |")
    return lines


def _build_defects_md(report: dict[str, Any]) -> list[str]:
    lines = [f"# Evaluation Defect Register — `{report['run_id']}`", ""]
    if not report["defects"]:
        lines.append("No defects recorded in this run.")
        return lines
    for d in report["defects"][:60]:
        lines.extend([
            f"### {d['id']} — {d['title']}",
            f"- **Severity:** {d['severity']} | **Capability:** {d['capability']} | **Scenario:** `{d['scenario_id']}` | **Confidence:** {d['confidence']}",
            f"- **Expected:** {d['expected']}",
            f"- **Actual:** {d['actual']}",
            f"- **Probable Subsystem:** `{d['probable_subsystem']}` | **Evidence:** `{d['evidence_file']}`",
            f"- **Reproduction:** `{d['reproduction']}`",
            "",
        ])
    return lines


def _build_worklist_md(report: dict[str, Any]) -> list[str]:
    lines = [f"# Prioritized Engineering Worklist — `{report['run_id']}`", ""]
    if not report["worklist"]:
        lines.append("No remediation items generated in this run.")
        return lines
    for w in report["worklist"][:45]:
        lines.extend([
            f"### {w['id']} [{w['priority']} / {w['severity']}] — {', '.join(w['defect_ids'])}",
            f"- **Subsystem:** `{w['subsystem']}`",
            f"- **Observed:** {w['observed_problem']}",
            f"- **Expected:** {w['expected_behavior']}",
            f"- **Acceptance Criteria:** {w['acceptance_criteria']}",
            f"- **Regression Test:** `{w['regression_tests']}`",
            "",
        ])
    return lines


def _build_report_md(report: dict[str, Any]) -> list[str]:
    env = report["environment"]
    s = report["summary"]
    lines = _build_summary_md(report) + [
        "",
        "## 2. Environment & Reproducibility",
        f"- OS: `{env['os_info']}` | Python: `{env['python_version']}` | Rust: `{env['rust_version']}`",
        f"- Inference Backend: `{env['inference_backend']}` | Inference Mode: `{report['inference_mode']}`",
        "",
        "## 3. Methodology & Scoring",
        "- Real `AppRuntime` executed via `crates/eval_bridge` (`companion-eval-bridge`) against isolated temporary SQLite/Engram directories.",
        "- Weights: Critical=5, High=3, Medium=2, Low=1 (`PARTIAL` = 0.5x weight; `SKIPPED`/`BLOCKED`/`INCONCLUSIVE` excluded from denominator).",
        "",
        "## 4. Domain Findings",
    ]
    for cap in ("conversation", "memory", "cove", "emotional", "context", "integration", "memory_grounding"):
        scens = [x for x in report["scenarios"] if x["capability"] == cap]
        passed = sum(1 for x in scens if x["status"] == "PASS")
        failed = sum(1 for x in scens if x["status"] == "FAIL")
        partial = sum(1 for x in scens if x["status"] == "PARTIAL")
        cs = report["capability_scores"].get(cap, {})
        lines.append(f"- **{cap.capitalize()}:** {passed}/{len(scens)} PASS, {failed} FAIL, {partial} PARTIAL — Verdict: **{cs.get('verdict', 'N/A')}**")
    lines.extend(["", "## 5. Critical & High-Severity Failures"])
    crit_high = s["critical_failures"] + s["high_failures"]
    if not crit_high:
        lines.append("None observed.")
    else:
        for item in crit_high[:25]:
            lines.append(f"- **[{item['weight'].upper()}] `{item['scenario_id']}.{item['assertion_id']}`:** {item['message'][:180]}")
    lines.extend([
        "",
        "## 6. Next Steps",
        "- Address P1–P3 items in [WORKLIST.md](WORKLIST.md) first, then re-run `python evaluation/run.py --all --mode deterministic`.",
    ])
    return lines


def _build_html(report: dict[str, Any]) -> str:
    s = report["summary"]
    bars = []
    y = 15
    for cap, cs in report["capability_scores"].items():
        val = cs["score"] if cs["score"] is not None else 0.0
        w = max(4, int(val * 3.0))
        color = "#10b981" if val >= 90 else ("#f59e0b" if val >= 70 else "#ef4444")
        bars.append(
            f'<text x="5" y="{y + 14}" font-size="13" fill="#e2e8f0">{html.escape(cap)}</text>'
            f'<rect x="130" y="{y}" width="{w}" height="18" rx="4" fill="{color}"/>'
            f'<text x="{140 + w}" y="{y + 14}" font-size="12" fill="#cbd5e1">{val:.1f}% ({html.escape(cs["verdict"])})</text>'
        )
        y += 28
    svg_h = max(60, y + 10)
    rows = []
    for sc in report["scenarios"]:
        badge_col = {"PASS": "#10b981", "FAIL": "#ef4444", "PARTIAL": "#f59e0b", "BLOCKED": "#6366f1"}.get(sc["status"], "#64748b")
        alist = "".join(
            f"<li><code>{html.escape(a['id'])}</code> [{html.escape(a['status'])}/{html.escape(a['weight'])}]: {html.escape(a.get('details', ''))}</li>"
            for a in sc.get("assertions", [])
        )
        rows.append(
            f"<details style='margin:6px 0;padding:8px;background:#1e293b;border-radius:6px'>"
            f"<summary><strong style='color:{badge_col}'>{html.escape(sc['status'])}</strong> "
            f"<code>{html.escape(sc['id'])}</code> — {html.escape(sc['name'])} ({sc['duration_ms']}ms)</summary>"
            f"<ul>{alist}</ul></details>"
        )
    w_rows = "".join(
        f"<li><strong>{html.escape(w['id'])} [{html.escape(w['priority'])}/{html.escape(w['severity'])}]</strong>: {html.escape(w['observed_problem'])}</li>"
        for w in report.get("worklist", [])
    )
    return f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"/><title>Companion Eval {html.escape(report['run_id'])}</title>
<style>body{{font-family:system-ui,sans-serif;background:#0f172a;color:#e2e8f0;max-width:1100px;margin:2rem auto;padding:0 1rem}}
.card{{background:#1e293b;padding:1rem;border-radius:8px;margin-bottom:1rem}}code{{color:#38bdf8}}</style></head>
<body><h1>Companion Evaluation Report — {html.escape(report['run_id'])}</h1>
<div class="card"><strong>Mode:</strong> {html.escape(report['mode'])} | <strong>Inference:</strong> {html.escape(report['inference_mode'])} |
<strong>Model:</strong> {html.escape(str(report['environment'].get('model_id')))} |
<strong>Assertions:</strong> {s['passed_assertions']}/{s['total_assertions']} PASS ({s['failed_assertions']} FAIL, {s['blocked_assertions']} BLOCKED)</div>
<div class="card"><h2>Capability Scores</h2><svg width="700" height="{svg_h}">{''.join(bars)}</svg></div>
<div class="card"><h2>Prioritized Worklist ({len(report.get('worklist', []))})</h2><ul>{w_rows or '<li>None</li>'}</ul></div>
<div class="card"><h2>Scenario Results ({len(rows)})</h2>{''.join(rows)}</div></body></html>"""
