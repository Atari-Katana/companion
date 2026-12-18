"""Scenario step dispatcher invoking real `CompanionBridge` and `MockDreadnoughtServer`."""

from __future__ import annotations

import concurrent.futures
import time
from typing import Any

from .assertions import interpolate_value, resolve_var_path
from .bridge import CompanionBridge
from .mock_dreadnought import MockDreadnoughtServer


def execute_step(
    step: dict[str, Any],
    bridge: CompanionBridge,
    server: MockDreadnoughtServer,
    variables: dict[str, Any],
    runtime_ctx: dict[str, Any],
    timeout_secs: float,
) -> Any:
    action = step["action"]
    params = interpolate_value(step.get("params") or {}, variables)

    if action == "set_mock_rules":
        server.set_rules(params.get("rules", []))
        res: Any = {"rules_count": len(params.get("rules", []))}
    elif action == "clear_http_records":
        server.clear_records()
        res = {"cleared": True}
    elif action == "restart_bridge":
        res = bridge.restart(
            data_dir=runtime_ctx["data_dir"],
            dreadnought_url=runtime_ctx["dreadnought_url"],
            model_id=runtime_ctx.get("model_id"),
            max_context_tokens=params.get("max_context_tokens", runtime_ctx.get("max_context_tokens")),
            extra=runtime_ctx.get("start_extra"),
        )
    elif action == "burst_send":
        res = _run_burst_send(params, bridge, timeout_secs)
    elif action == "stress_loops":
        res = _run_stress_loops(params, bridge, timeout_secs)
    elif action == "send_concurrent_pair":
        res = _run_concurrent_pair(params, bridge, timeout_secs)
    elif action in {
        "drain_events",
        "runtime_info",
        "wait_ms",
        "send_message",
        "cancel_generation",
        "new_conversation",
        "select_conversation",
        "rename_conversation",
        "delete_conversation",
        "list_conversations",
        "list_messages",
        "set_verify_enabled",
        "set_tools_enabled",
        "memory_list_facts",
        "memory_recall",
        "memory_recall_bundle",
        "memory_fact_history",
        "memory_recall_as_of",
        "memory_open_conflicts",
        "memory_list_provenance",
        "memory_evidence_links",
        "memory_store_fact",
        "memory_store_provenance_fact",
        "memory_seed_bulk",
        "memory_extract_turn",
        "memory_consolidate",
        "memory_consolidate_with_llm",
        "memory_rollback_facts",
        "memory_delete_persona",
        "memory_embedder_backend",
        "verify_list_reports",
        "verify_run_direct",
        "persona_snapshot",
        "persona_list",
        "persona_create",
        "persona_switch",
        "persona_delete",
        "emotion_apply_text",
        "emotion_apply_external",
        "emotion_tick",
        "emotion_flush",
        "emotion_map_text",
        "context_assemble",
        "context_classify",
    }:
        call_timeout = max(timeout_secs + 5.0, 90.0) if action == "memory_seed_bulk" else timeout_secs + 5.0
        res = bridge.call(action, params, timeout=call_timeout)
    else:
        raise ValueError(f"unsupported step action '{action}'")

    if step.get("save_as"):
        variables[step["save_as"]] = res
    if action == "send_message":
        runtime_ctx.setdefault("turns", []).append(res)
    return res


def _run_concurrent_pair(params: dict[str, Any], bridge: CompanionBridge, timeout_secs: float) -> dict[str, Any]:
    conv_a = params["conv_a"]
    conv_b = params["conv_b"]
    text_a = params["text_a"]
    text_b = params["text_b"]
    delay_ms = int(params.get("stagger_ms", 15))
    q_a = bridge.call("send_message", {"conversation_id": conv_a, "text": text_a, "wait_terminal": False}, timeout=timeout_secs)
    if delay_ms > 0:
        time.sleep(delay_ms / 1000.0)
    q_b = bridge.call("send_message", {"conversation_id": conv_b, "text": text_b, "wait_terminal": False}, timeout=timeout_secs)

    cur = min(q_a["cursor"], q_b["cursor"])
    done_a = done_b = False
    deadline = time.time() + min(timeout_secs, 20.0)
    msgs_a: list[dict[str, Any]] = []
    msgs_b: list[dict[str, Any]] = []
    while time.time() < deadline and not (done_a and done_b):
        msgs_a = bridge.call("list_messages", {"conversation_id": conv_a}, timeout=timeout_secs)["messages"]
        msgs_b = bridge.call("list_messages", {"conversation_id": conv_b}, timeout=timeout_secs)["messages"]
        asst_a = [m for m in msgs_a if m["role"] == "assistant"]
        asst_b = [m for m in msgs_b if m["role"] == "assistant"]
        done_a = bool(asst_a) and all(m["status"] in {"completed", "cancelled", "error"} for m in asst_a)
        done_b = bool(asst_b) and all(m["status"] in {"completed", "cancelled", "error"} for m in asst_b)
        if not (done_a and done_b):
            time.sleep(0.03)
    return {
        "done_a": done_a,
        "done_b": done_b,
        "cursor_start": cur,
        "messages_a": msgs_a,
        "messages_b": msgs_b,
    }


def _run_burst_send(params: dict[str, Any], bridge: CompanionBridge, timeout_secs: float) -> dict[str, Any]:
    cid = params.get("conversation_id")
    prompts = params.get("prompts") or [f"Rapid burst prompt #{i}" for i in range(int(params.get("count", 4)))]
    gap_ms = int(params.get("gap_ms", 10))
    for p in prompts:
        call_p: dict[str, Any] = {"text": p, "wait_terminal": False}
        if cid:
            call_p["conversation_id"] = cid
        bridge.call("send_message", call_p, timeout=timeout_secs)
        if gap_ms > 0:
            time.sleep(gap_ms / 1000.0)

    deadline = time.time() + min(timeout_secs, 25.0)
    terminal_count = 0
    user_count_expected = len(prompts)
    while time.time() < deadline:
        msgs = bridge.call("list_messages", {"conversation_id": cid} if cid else {}, timeout=timeout_secs)["messages"]
        users = [m for m in msgs if m["role"] == "user"]
        assts = [m for m in msgs if m["role"] == "assistant"]
        settled = [m for m in assts if m["status"] in {"completed", "cancelled", "error"}]
        if len(users) >= user_count_expected and len(settled) == len(assts) and len(assts) >= 1:
            terminal_count = len(settled)
            if len(settled) == len(users) or time.time() + 0.2 > deadline:
                break
        time.sleep(0.05)
    msgs = bridge.call("list_messages", {"conversation_id": cid} if cid else {}, timeout=timeout_secs)["messages"]
    return {
        "submitted": len(prompts),
        "user_persisted": sum(1 for m in msgs if m["role"] == "user"),
        "assistant_total": sum(1 for m in msgs if m["role"] == "assistant"),
        "assistant_terminal": sum(1 for m in msgs if m["role"] == "assistant" and m["status"] in {"completed", "cancelled", "error"}),
        "terminal_count": terminal_count,
        "messages": msgs,
    }


def _run_stress_loops(params: dict[str, Any], bridge: CompanionBridge, timeout_secs: float) -> dict[str, Any]:
    count = min(int(params.get("turns", 12)), 40)
    cid = params.get("conversation_id")
    prefix = params.get("prefix", "Stress turn")
    t0 = time.time()
    completed = 0
    errors = 0
    for i in range(count):
        if time.time() - t0 > min(timeout_secs, 45.0):
            break
        res = bridge.call(
            "send_message",
            {"conversation_id": cid, "text": f"{prefix} {i}: project anchor delta-{i}", "wait_terminal": True, "timeout_ms": 15000},
            timeout=timeout_secs,
        )
        if res["terminal_event"]["kind"] == "StreamFinished":
            completed += 1
        else:
            errors += 1
    msgs = bridge.call("list_messages", {"conversation_id": cid} if cid else {}, timeout=timeout_secs)["messages"]
    return {
        "attempted": count,
        "completed": completed,
        "errors": errors,
        "duration_secs": round(time.time() - t0, 3),
        "total_messages": len(msgs),
    }


def collect_var(variables: dict[str, Any], target: str) -> Any:
    return resolve_var_path(variables, target if target.startswith("$") else f"${target}")
