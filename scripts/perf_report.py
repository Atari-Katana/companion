#!/usr/bin/env python3
"""Permanent benchmark history tracker, CSV exporter, and Markdown lifecycle/comparison reporter."""

import argparse
import csv
import json
from pathlib import Path
from typing import Any


def load_json(path: Path) -> dict[str, Any]:
    with path.open("r", encoding="utf-8") as f:
        return json.load(f)


def append_history(data: dict[str, Any], history_path: Path, baseline_path: Path | None) -> None:
    history_path.parent.mkdir(parents=True, exist_ok=True)
    prev: dict[str, Any] | None = None
    if history_path.exists():
        lines = [ln.strip() for ln in history_path.read_text(encoding="utf-8").splitlines() if ln.strip()]
        if lines:
            prev = json.loads(lines[-1])
    base = load_json(baseline_path) if baseline_path and baseline_path.exists() else None
    entry = {
        "timestamp": data.get("timestamp"),
        "commit": data.get("environment", {}).get("git_commit"),
        "benchmark_version": "perf_suite_v1",
        "tag": data.get("tag"),
        "mode": data.get("mode"),
        "environment": data.get("environment"),
        "metrics": extract_headline_metrics(data),
        "vs_baseline": diff_metrics(extract_headline_metrics(data), extract_headline_metrics(base)) if base else None,
        "vs_previous": diff_metrics(extract_headline_metrics(data), prev.get("metrics", {})) if prev else None,
    }
    with history_path.open("a", encoding="utf-8") as f:
        f.write(json.dumps(entry) + "\n")
    print(f"Appended history entry to {history_path}")


def extract_headline_metrics(data: dict[str, Any] | None) -> dict[str, float]:
    if not data:
        return {}
    out: dict[str, float] = {}
    bl = data.get("baseline_and_lifecycle")
    if bl:
        out["direct_greedy_decode_tok_s"] = bl["direct_greedy"]["decode_tok_s"]["mean"]
        out["direct_greedy_ttft_ms"] = bl["direct_greedy"]["ttft_ms"]["mean"]
        out["direct_matched_decode_tok_s"] = bl["direct_matched_sampling"]["decode_tok_s"]["mean"]
        out["direct_matched_ttft_ms"] = bl["direct_matched_sampling"]["ttft_ms"]["mean"]
        out["companion_decode_tok_s"] = bl["companion_e2e"]["decode_tok_s"]["mean"]
        out["companion_e2e_tok_s"] = bl["companion_e2e"]["e2e_tok_s"]["mean"]
        out["companion_ttft_mean_ms"] = bl["companion_e2e"]["ttft_ms"]["mean"]
        out["companion_ttft_p95_ms"] = bl["companion_e2e"]["ttft_ms"]["p95"]
        out["companion_itl_p50_ms"] = bl["companion_e2e"]["itl_p50_ms"]
        out["retention_vs_greedy_pct"] = bl["throughput_retention_vs_greedy_pct"]
        out["retention_vs_matched_pct"] = bl["throughput_retention_vs_matched_pct"]
        out["pre_inference_mean_ms"] = bl["lifecycle_report"]["pre_inference_mean_ms"]
    return out


def diff_metrics(cur: dict[str, float], ref: dict[str, float]) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for k, v in cur.items():
        if k in ref and ref[k] != 0:
            pct = (v - ref[k]) / abs(ref[k]) * 100.0
            out[k] = {"current": round(v, 3), "ref": round(ref[k], 3), "pct_delta": round(pct, 2)}
    return out


def export_csvs(data: dict[str, Any], out_dir: Path, prefix: str) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    bl = data.get("baseline_and_lifecycle")
    if bl:
        lr = bl.get("lifecycle_report", {})
        stages_path = out_dir / f"{prefix}-lifecycle.csv"
        with stages_path.open("w", newline="", encoding="utf-8") as f:
            w = csv.writer(f)
            w.writerow(["stage", "count", "mean_ms", "median_ms", "p95_ms", "p99_ms", "exclusive_mean_ms", "exclusive_p95_ms", "queue_wait_mean_ms"])
            for s in lr.get("stages", []):
                w.writerow([s["label"], s["count"], round(s["mean_ms"], 4), round(s["median_ms"], 4), round(s["p95_ms"], 4), round(s["p99_ms"], 4), round(s["exclusive_mean_ms"], 4), round(s["exclusive_p95_ms"], 4), round(s["queue_wait_mean_ms"], 4)])
        print(f"Wrote {stages_path}")
    mem = data.get("memory")
    if mem:
        mp = out_dir / f"{prefix}-memory.csv"
        with mp.open("w", newline="", encoding="utf-8") as f:
            w = csv.writer(f)
            w.writerow(["tier", "actual", "cold_open_ms", "embed_mean_ms", "cold_recall_ms", "warm_recall_ms", "needle_hit_rate", "list_count_ms", "persist_mean_ms", "live_ttft_ms", "live_decode_tok_s", "rss_kib", "db_bytes"])
            for t in mem.get("tiers", []):
                w.writerow([t["target_memories"], t["actual_memories"], round(t["cold_open_ms"], 3), round(t["embed_single_ms"]["mean"], 3), round(t["cold_recall_ms"]["mean"], 3), round(t["warm_recall_ms"]["mean"], 3), t["needle_hit_rate"], round(t["list_count_ms"], 3), round(t["persist_fact_ms"]["mean"], 3), round(t["live_ttft_ms"]["mean"], 3), round(t["live_decode_tok_s"]["mean"], 3), t["rss_kib"], t["db_bytes"]])
        print(f"Wrote {mp}")
    conc = data.get("concurrency")
    if conc:
        cp = out_dir / f"{prefix}-concurrency.csv"
        with cp.open("w", newline="", encoding="utf-8") as f:
            w = csv.writer(f)
            w.writerow(["concurrency", "succeeded", "failed", "agg_e2e_tok_s", "per_conv_decode_tok_s", "ttft_mean_ms", "ttft_p95_ms", "itl_p50_ms", "itl_p95_ms", "queue_wait_mean_ms", "post_turn_survived", "post_turn_cancelled", "rss_after_kib"])
            for lv in conc.get("levels", []):
                w.writerow([lv["concurrency"], lv["succeeded_turns"], lv["failed_or_cancelled_turns"], round(lv["aggregate_e2e_tok_s"], 2), round(lv["per_conv_decode_tok_s"]["mean"], 2), round(lv["ttft_ms"]["mean"], 2), round(lv["ttft_ms"]["p95"], 2), round(lv["itl_p50_ms"], 2), round(lv["itl_p95_ms"], 2), round(lv["queue_wait_mean_ms"], 2), lv["post_turn_survived"], lv["post_turn_cancelled"], lv["rss_after_kib"]])
        print(f"Wrote {cp}")
    ls = data.get("long_session")
    if ls:
        lp = out_dir / f"{prefix}-long-session.csv"
        with lp.open("w", newline="", encoding="utf-8") as f:
            w = csv.writer(f)
            w.writerow(["turn", "ttft_mean_ms", "decode_tok_s", "session_lookup_ms", "memory_retrieval_ms", "context_assembly_ms", "token_counting_ms", "history_loaded", "history_retained", "rss_kib", "db_bytes", "alive_tasks"])
            for c in ls.get("checkpoints", []):
                w.writerow([c["turn"], round(c["ttft_mean_ms"], 2), round(c["decode_tok_s_mean"], 2), round(c["session_lookup_ms"], 3), round(c["memory_retrieval_ms"], 3), round(c["context_assembly_ms"], 3), round(c["token_counting_ms"], 3), c["history_loaded"], c["history_retained"], c["rss_kib"], c["db_bytes"], c["alive_tokio_tasks"]])
        print(f"Wrote {lp}")


def render_lifecycle_md(data: dict[str, Any]) -> str:
    bl = data.get("baseline_and_lifecycle") or {}
    lr = bl.get("lifecycle_report") or {}
    lines = [
        "| Stage | Count | Mean (ms) | Median (ms) | p95 (ms) | p99 (ms) | Excl Mean (ms) |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for s in lr.get("stages", []):
        lines.append(
            f"| {s['label']} | {s['count']} | {s['mean_ms']:.3f} | {s['median_ms']:.3f} | {s['p95_ms']:.3f} | {s['p99_ms']:.3f} | {s['exclusive_mean_ms']:.3f} |"
        )
    return "\n".join(lines)


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("input", type=Path, help="Benchmark JSON file from perf_suite")
    p.add_argument("--baseline", type=Path, default=None)
    p.add_argument("--history", type=Path, default=Path("docs/benchmarks/history.jsonl"))
    p.add_argument("--csv-dir", type=Path, default=Path("docs/benchmarks"))
    p.add_argument("--prefix", type=str, default=None)
    p.add_argument("--md-lifecycle", type=Path, default=None)
    args = p.parse_args()

    data = load_json(args.input)
    prefix = args.prefix or args.input.stem
    append_history(data, args.history, args.baseline)
    export_csvs(data, args.csv_dir, prefix)
    if args.md_lifecycle:
        args.md_lifecycle.parent.mkdir(parents=True, exist_ok=True)
        args.md_lifecycle.write_text(render_lifecycle_md(data) + "\n", encoding="utf-8")
        print(f"Wrote {args.md_lifecycle}")


if __name__ == "__main__":
    main()
