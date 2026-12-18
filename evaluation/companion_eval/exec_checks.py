"""Assertion evaluation logic for Conversation, Memory, CoVe, Emotion, Context, and Integration."""

from __future__ import annotations

import re
from typing import Any

from .assertions import interpolate_value, make_result, resolve_var_path
from .mgi_checks import (
    check_mgi_bundle,
    check_mgi_conflicts,
    check_mgi_links,
    check_mgi_provenance,
)
from .mock_dreadnought import RecordedRequest


def evaluate_assertion(
    assertion: dict[str, Any],
    variables: dict[str, Any],
    http_records: list[RecordedRequest],
    events_log: list[dict[str, Any]],
) -> dict[str, Any]:
    check = assertion["check"]
    params = interpolate_value(assertion.get("params") or {}, variables)

    if check == "turn_status_equals":
        turn = _get_target(params, variables)
        if not isinstance(turn, dict) or "terminal_event" not in turn:
            return make_result(assertion, "FAIL", f"missing turn result: {turn}")
        actual = turn["terminal_event"].get("kind")
        exp = params["expected"]
        ok = actual == exp
        return make_result(assertion, "PASS" if ok else "FAIL", f"terminal={actual}, expected={exp}")

    if check == "turn_content_contains":
        return _check_text_contains(assertion, _extract_turn_text(params, variables), params, require_all=True)

    if check == "turn_content_not_contains":
        return _check_text_forbidden(assertion, _extract_turn_text(params, variables), params)

    if check == "turn_content_any_of":
        txt = _extract_turn_text(params, variables).lower()
        needles = [str(x).lower() for x in params.get("substrings", [])]
        hit = [n for n in needles if n in txt]
        return make_result(assertion, "PASS" if hit else "FAIL", f"matched={hit} in '{txt[:160]}'")

    if check == "turn_reasoning_separated":
        turn = _get_target(params, variables)
        te = (turn or {}).get("terminal_event", {})
        fc = str(te.get("final_content") or "")
        fr = te.get("final_reasoning") or ""
        msgs = [m for m in (turn or {}).get("messages", []) if m.get("role") == "assistant"]
        last_asst = msgs[-1] if msgs else {}
        no_think_in_content = "<think>" not in fc and "</think>" not in fc
        has_reasoning = bool(str(fr).strip()) and bool(str(last_asst.get("reasoning_content") or "").strip())
        ok = no_think_in_content and has_reasoning
        return make_result(assertion, "PASS" if ok else "FAIL", f"no_think_in_content={no_think_in_content}, has_reasoning={has_reasoning}")

    if check == "streaming_deltas_coherent":
        turn = _get_target(params, variables)
        evs = [e["event"] for e in (turn or {}).get("events", [])]
        deltas = [e.get("delta", "") for e in evs if e.get("kind") == "StreamContentDelta"]
        te = (turn or {}).get("terminal_event", {})
        fc = str(te.get("final_content") or "")
        non_empty = len(deltas) >= int(params.get("min_deltas", 1))
        ok = non_empty and (("".join(deltas) == fc) or bool(params.get("allow_final_override")))
        return make_result(assertion, "PASS" if ok else "FAIL", f"deltas={len(deltas)}, final_len={len(fc)}")

    if check == "messages_match_db":
        return _check_messages_db(assertion, params, variables)

    if check == "memory_facts_check":
        return _check_memory_facts(assertion, params, variables)

    if check == "verify_report_check":
        return _check_verify_report(assertion, params, variables)

    if check == "http_requests_check":
        return _check_http_requests(assertion, params, http_records)

    if check == "emotion_state_check":
        return _check_emotion_state(assertion, params, variables)

    if check == "classifier_check":
        return _check_classifier(assertion, params, variables)

    if check == "context_check":
        return _check_context(assertion, params, variables)

    if check == "event_order_check":
        return _check_event_order(assertion, params, variables, events_log)

    if check == "var_condition":
        return _check_var_condition(assertion, params, variables)

    if check == "cove_improvement_compare":
        return _check_cove_compare(assertion, params, variables)

    if check == "mgi_bundle_check":
        return check_mgi_bundle(assertion, params, _get_target(params, variables))

    if check == "mgi_provenance_check":
        return check_mgi_provenance(assertion, params, _get_target(params, variables))

    if check == "mgi_conflicts_check":
        return check_mgi_conflicts(assertion, params, _get_target(params, variables))

    if check == "mgi_links_check":
        return check_mgi_links(assertion, params, _get_target(params, variables))

    return make_result(assertion, "INCONCLUSIVE", f"unknown check '{check}'")


def _get_target(params: dict[str, Any], variables: dict[str, Any]) -> Any:
    tgt = params.get("target")
    if tgt is None:
        return None
    if isinstance(tgt, str):
        return resolve_var_path(variables, tgt if tgt.startswith("$") else f"${tgt}")
    return tgt


def _extract_turn_text(params: dict[str, Any], variables: dict[str, Any]) -> str:
    tgt = _get_target(params, variables)
    if isinstance(tgt, str):
        return tgt
    if isinstance(tgt, dict):
        if "terminal_event" in tgt:
            return str(tgt["terminal_event"].get("final_content") or tgt["terminal_event"].get("error") or "")
        if "final_content" in tgt:
            return str(tgt.get("final_content") or "")
        if "messages" in tgt and tgt["messages"]:
            return str(tgt["messages"][-1].get("content") or "")
    return str(tgt or "")


def _check_text_contains(assertion: dict[str, Any], text: str, params: dict[str, Any], require_all: bool = True) -> dict[str, Any]:
    low = text.lower()
    subs = [str(s) for s in params.get("substrings", [])]
    missing = [s for s in subs if s.lower() not in low]
    if params.get("regex"):
        if not re.search(params["regex"], text, re.IGNORECASE):
            missing.append(f"/{params['regex']}/")
    ok = (len(missing) == 0) if require_all else (len(missing) < len(subs))
    return make_result(assertion, "PASS" if ok else "FAIL", f"missing={missing}, preview='{text[:160]}'")


def _check_text_forbidden(assertion: dict[str, Any], text: str, params: dict[str, Any]) -> dict[str, Any]:
    low = text.lower()
    hits = [s for s in params.get("substrings", []) if str(s).lower() in low]
    return make_result(assertion, "PASS" if not hits else "FAIL", f"forbidden_hits={hits}, preview='{text[:160]}'")


def _check_messages_db(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    tgt = _get_target(params, variables)
    msgs = tgt.get("messages", []) if isinstance(tgt, dict) else (tgt or [])
    ids = [m["id"] for m in msgs]
    if len(ids) != len(set(ids)):
        return make_result(assertion, "FAIL", "duplicate message IDs found in SQLite")
    created = [m["created_at"] for m in msgs]
    if created != sorted(created):
        return make_result(assertion, "FAIL", "messages not in chronological order")
    if params.get("min_count") is not None and len(msgs) < int(params["min_count"]):
        return make_result(assertion, "FAIL", f"message count {len(msgs)} < {params['min_count']}")
    if params.get("last_role") and (not msgs or msgs[-1]["role"] != params["last_role"]):
        return make_result(assertion, "FAIL", f"last role mismatch: {msgs[-1]['role'] if msgs else 'none'}")
    if params.get("last_status") and (not msgs or msgs[-1]["status"] != params["last_status"]):
        return make_result(assertion, "FAIL", f"last status mismatch: {msgs[-1]['status'] if msgs else 'none'}")
    if params.get("must_match_terminal") and isinstance(tgt, dict) and "terminal_event" in tgt:
        fc = tgt["terminal_event"].get("final_content")
        asst = [m for m in msgs if m["role"] == "assistant"]
        if not asst or (fc is not None and asst[-1]["content"] != fc):
            return make_result(assertion, "FAIL", f"DB content != terminal_event final_content")
    if params.get("must_contain_all"):
        joined = "\n".join(str(m.get("content", "")) for m in msgs).lower()
        missing = [s for s in params["must_contain_all"] if str(s).lower() not in joined]
        if missing:
            return make_result(assertion, "FAIL", f"DB missing substrings: {missing}")
    if params.get("must_not_contain_any"):
        joined = "\n".join(str(m.get("content", "")) for m in msgs).lower()
        hits = [s for s in params["must_not_contain_any"] if str(s).lower() in joined]
        if hits:
            return make_result(assertion, "FAIL", f"DB contains forbidden substrings (contamination): {hits}")
    return make_result(assertion, "PASS", f"verified {len(msgs)} ordered SQLite messages")


def _check_memory_facts(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    tgt = _get_target(params, variables)
    facts = tgt.get("facts", []) if isinstance(tgt, dict) else (tgt or [])
    texts = [str(f.get("text", "")) for f in facts]
    joined = "\n".join(texts).lower()
    expected = [str(s) for s in params.get("must_contain_all", [])]
    forbidden = [str(s) for s in params.get("must_not_contain_any", [])]
    hits = [s for s in expected if s.lower() in joined]
    missing = [s for s in expected if s.lower() not in joined]
    bad_hits = [s for s in forbidden if s.lower() in joined]
    metrics = {
        "facts_returned": len(facts),
        "expected_total": len(expected),
        "expected_found": len(hits),
        "forbidden_hits": len(bad_hits),
    }
    if params.get("min_count") is not None and len(facts) < int(params["min_count"]):
        return make_result(assertion, "FAIL", f"fact count {len(facts)} < {params['min_count']}", metrics=metrics)
    if params.get("exact_count") is not None and len(facts) != int(params["exact_count"]):
        return make_result(assertion, "FAIL", f"fact count {len(facts)} != {params['exact_count']}", metrics=metrics)
    if missing or bad_hits:
        return make_result(assertion, "FAIL", f"missing={missing}, contamination={bad_hits}, facts={texts[:5]}", metrics=metrics)
    return make_result(assertion, "PASS", f"facts={len(facts)}, expected_matched={len(hits)}/{len(expected)}", metrics=metrics)


def _check_verify_report(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    tgt = _get_target(params, variables)
    if isinstance(tgt, dict) and "reports" in tgt:
        reports = tgt["reports"]
    elif isinstance(tgt, dict) and "report" in tgt:
        reports = [tgt["report"]]
    else:
        reports = []
    if params.get("min_reports") is not None and len(reports) < int(params["min_reports"]):
        return make_result(assertion, "FAIL", f"reports={len(reports)} < {params['min_reports']}")
    if params.get("exact_reports") is not None and len(reports) != int(params["exact_reports"]):
        return make_result(assertion, "FAIL", f"reports={len(reports)} != {params['exact_reports']}")
    if not reports:
        expects_content = any(
            params.get(k) is not None
            for k in ("was_revised", "min_qa_items", "min_discrepancies", "discrepancy_severity")
        )
        if expects_content:
            return make_result(assertion, "FAIL", "expected verification report, got 0 reports")
        return make_result(assertion, "PASS", "verified zero verification reports")
    rep = reports[-1]
    if params.get("was_revised") is not None and bool(rep.get("was_revised")) != bool(params["was_revised"]):
        return make_result(assertion, "FAIL", f"was_revised={rep.get('was_revised')} != {params['was_revised']}")
    if params.get("min_qa_items") is not None and len(rep.get("qa_items", [])) < int(params["min_qa_items"]):
        return make_result(assertion, "FAIL", f"qa_items={len(rep.get('qa_items', []))}")
    if params.get("min_discrepancies") is not None and len(rep.get("discrepancies", [])) < int(params["min_discrepancies"]):
        return make_result(assertion, "FAIL", f"discrepancies={len(rep.get('discrepancies', []))}")
    if params.get("discrepancy_severity"):
        sevs = [d.get("severity") for d in rep.get("discrepancies", [])]
        if params["discrepancy_severity"] not in sevs:
            return make_result(assertion, "FAIL", f"expected severity {params['discrepancy_severity']} not in {sevs}")
    if params.get("verification_status") and rep.get("status") != params["verification_status"]:
        return make_result(assertion, "FAIL", f"status={rep.get('status')} != {params['verification_status']}")
    verdicts = rep.get("claim_verdicts", [])
    if params.get("min_claim_verdicts") is not None and len(verdicts) < int(params["min_claim_verdicts"]):
        return make_result(assertion, "FAIL", f"claim_verdicts={len(verdicts)} < {params['min_claim_verdicts']}")
    if params.get("require_claim_outcomes"):
        outcomes = {str(v.get("outcome", "")) for v in verdicts}
        missing_out = [o for o in params["require_claim_outcomes"] if o not in outcomes]
        if missing_out:
            return make_result(assertion, "FAIL", f"missing claim outcomes {missing_out} in {outcomes}")
    return make_result(assertion, "PASS", f"reports={len(reports)}, qa={len(rep.get('qa_items', []))}, discrepancies={len(rep.get('discrepancies', []))}, status={rep.get('status')}")


def _check_http_requests(assertion: dict[str, Any], params: dict[str, Any], http_records: list[RecordedRequest]) -> dict[str, Any]:
    recs = [r for r in http_records if r.path.endswith("/chat/completions")]
    kind = params.get("task_kind")
    if kind:
        recs = [r for r in recs if r.task_kind == kind]
    if params.get("min_count") is not None and len(recs) < int(params["min_count"]):
        return make_result(assertion, "FAIL", f"http count {len(recs)} < {params['min_count']} (kind={kind})")
    if not recs and params.get("exact_count") != 0:
        return make_result(assertion, "FAIL", f"no matching HTTP requests recorded (kind={kind})")
    if params.get("exact_count") is not None and len(recs) != int(params["exact_count"]):
        return make_result(assertion, "FAIL", f"http count {len(recs)} != {params['exact_count']}")
    inspect_recs = [recs[-1]] if params.get("last_only") and recs else recs
    serialized = "\n".join(str(r.body) for r in inspect_recs).lower()
    forb = [s for s in params.get("forbid_substrings", []) if str(s).lower() in serialized]
    reqd = [s for s in params.get("require_substrings", []) if str(s).lower() not in serialized]
    if forb or reqd:
        return make_result(assertion, "FAIL", f"http payload check failed: forbidden_hits={forb}, missing={reqd}")
    return make_result(assertion, "PASS", f"inspected {len(inspect_recs)} HTTP request(s) cleanly")


def _check_emotion_state(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    tgt = _get_target(params, variables) or {}
    insp = tgt.get("inspector") or tgt.get("emotion_inspector") or tgt
    if params.get("applied") is not None and bool(tgt.get("applied")) != bool(params["applied"]):
        return make_result(assertion, "FAIL", f"applied={tgt.get('applied')} != {params['applied']}")
    pad = insp.get("pad", [0.0, 0.0, 0.0])
    checks = [
        ("pleasure_gt", pad[0] > float(params["pleasure_gt"]) if "pleasure_gt" in params else True),
        ("pleasure_lt", pad[0] < float(params["pleasure_lt"]) if "pleasure_lt" in params else True),
        ("arousal_gt", pad[1] > float(params["arousal_gt"]) if "arousal_gt" in params else True),
        ("arousal_lt", pad[1] < float(params["arousal_lt"]) if "arousal_lt" in params else True),
        ("dominance_gt", pad[2] > float(params["dominance_gt"]) if "dominance_gt" in params else True),
        ("dominance_lt", pad[2] < float(params["dominance_lt"]) if "dominance_lt" in params else True),
        ("longing_gt", float(insp.get("longing_intensity", 0.0)) > float(params["longing_gt"]) if "longing_gt" in params else True),
    ]
    failed = [k for k, ok in checks if not ok]
    if params.get("label_in"):
        lbls = {str(insp.get("basic_label", "")), str(insp.get("compound_label") or "")}
        if not any(x in lbls for x in params["label_in"]):
            failed.append(f"label={lbls} not in {params['label_in']}")
    if params.get("prose_contains"):
        prose = str(insp.get("prompt_prose", "")).lower()
        for sub in params["prose_contains"]:
            if str(sub).lower() not in prose:
                failed.append(f"prose missing '{sub}'")
    if failed:
        return make_result(assertion, "FAIL", f"emotion check failed {failed}; pad={pad}, label={insp.get('basic_label')}/{insp.get('compound_label')}")
    return make_result(assertion, "PASS", f"pad={[round(x, 3) for x in pad]}, label={insp.get('basic_label')}, compound={insp.get('compound_label')}")


def _check_classifier(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    tgt = _get_target(params, variables) or {}
    cat = tgt.get("category")
    allowed = params.get("category_in", [])
    if allowed and cat not in allowed:
        return make_result(assertion, "FAIL", f"category={cat} not in {allowed}")
    if params.get("should_extract") is not None and bool(tgt.get("should_extract_to_engram")) != bool(params["should_extract"]):
        return make_result(assertion, "FAIL", f"should_extract={tgt.get('should_extract_to_engram')} != {params['should_extract']}")
    return make_result(assertion, "PASS", f"category={cat}, should_extract={tgt.get('should_extract_to_engram')}")


def _check_context(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    tgt = _get_target(params, variables) or {}
    msgs = tgt.get("messages", [])
    sys_msg = "\n".join(str(m.get("content", "")) for m in msgs if m.get("role") == "system")
    all_txt = "\n".join(str(m.get("content", "")) for m in msgs)
    if params.get("max_estimated_tokens") is not None and int(tgt.get("estimated_tokens", 0)) > int(params["max_estimated_tokens"]):
        return make_result(assertion, "FAIL", f"estimated_tokens={tgt.get('estimated_tokens')} > {params['max_estimated_tokens']}")
    if params.get("retained_lte") is not None and int(tgt.get("retained_history_turns", 0)) > int(params["retained_lte"]):
        return make_result(assertion, "FAIL", f"retained={tgt.get('retained_history_turns')} > {params['retained_lte']}")
    if params.get("retained_gte") is not None and int(tgt.get("retained_history_turns", 0)) < int(params["retained_gte"]):
        return make_result(assertion, "FAIL", f"retained={tgt.get('retained_history_turns')} < {params['retained_gte']}")
    if params.get("last_role") and (not msgs or msgs[-1]["role"] != params["last_role"]):
        return make_result(assertion, "FAIL", f"last role={msgs[-1]['role'] if msgs else 'none'}")
    if params.get("last_contains") and (not msgs or params["last_contains"] not in str(msgs[-1]["content"])):
        return make_result(assertion, "FAIL", f"last message missing '{params['last_contains']}'")
    non_sys = [m for m in msgs if m.get("role") != "system"]
    if params.get("first_non_system_role") and (not non_sys or non_sys[0]["role"] != params["first_non_system_role"]):
        return make_result(assertion, "FAIL", f"first non-system role={non_sys[0]['role'] if non_sys else 'none'}")
    if params.get("sys_order"):
        positions = [sys_msg.find(tok) for tok in params["sys_order"]]
        if any(p < 0 for p in positions) or positions != sorted(positions):
            return make_result(assertion, "FAIL", f"system priority order {params['sys_order']} violated: {positions}")
    missing = [s for s in params.get("must_contain", []) if s not in all_txt]
    forb = [s for s in params.get("must_not_contain", []) if s in all_txt]
    if missing or forb:
        return make_result(assertion, "FAIL", f"context missing={missing}, forbidden={forb}")
    return make_result(assertion, "PASS", f"tokens={tgt.get('estimated_tokens')}, retained={tgt.get('retained_history_turns')}/{tgt.get('total_history_records')}")


def _check_event_order(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any], events_log: list[dict[str, Any]]) -> dict[str, Any]:
    tgt = _get_target(params, variables)
    evs = [e["event"] for e in (tgt.get("events", []) if isinstance(tgt, dict) else events_log)]
    if params.get("verify_stages_ordered"):
        stages = [e["stage"] for e in evs if e.get("kind") == "VerificationProgress"]
        if len(stages) < 4:
            return make_result(assertion, "FAIL", f"expected CoV stage progression, got {stages}")
    kinds = [e.get("kind") for e in evs]
    seq = params.get("subsequence", [])
    idx = 0
    for k in kinds:
        if idx < len(seq) and k == seq[idx]:
            idx += 1
    if seq and idx < len(seq):
        return make_result(assertion, "FAIL", f"event subsequence {seq} not observed in {kinds}")
    return make_result(assertion, "PASS", f"verified event sequence ({len(kinds)} events)")


def _check_var_condition(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    raw_left = assertion.get("params", {}).get("left")
    left = resolve_var_path(variables, raw_left) if isinstance(raw_left, str) and raw_left.startswith("$") else params.get("left")
    op = params.get("op", "eq")
    raw_right = assertion.get("params", {}).get("right")
    right = resolve_var_path(variables, raw_right) if isinstance(raw_right, str) and raw_right.startswith("$") else params.get("right")
    if left is None or right is None:
        return make_result(assertion, "FAIL", f"missing operand: {left} {op} {right}")
    ok = (
        left == right if op == "eq" else
        left != right if op == "ne" else
        float(left) >= float(right) if op == "gte" else
        float(left) <= float(right) if op == "lte" else
        float(left) > float(right) if op == "gt" else
        float(left) < float(right) if op == "lt" else
        False
    )
    return make_result(assertion, "PASS" if ok else "FAIL", f"{left} {op} {right}")


def _check_cove_compare(assertion: dict[str, Any], params: dict[str, Any], variables: dict[str, Any]) -> dict[str, Any]:
    off_txt = _extract_turn_text({"target": params["off_var"]}, variables)
    on_txt = _extract_turn_text({"target": params["on_var"]}, variables)
    wrong = str(params.get("wrong_claim", "")).lower()
    right = str(params.get("right_claim", "")).lower()
    off_bad = wrong in off_txt.lower()
    on_good = right in on_txt.lower() and wrong not in on_txt.lower()
    if off_bad and on_good:
        return make_result(assertion, "PASS", f"CoVe corrected '{wrong}' -> '{right}'")
    if on_good:
        return make_result(assertion, "PARTIAL", f"CoVe ON right, but CoVe OFF did not emit wrong claim", partial_credit=0.5)
    return make_result(assertion, "FAIL", f"off='{off_txt[:80]}' on='{on_txt[:80]}'")
