"""MGI-specific evaluation assertion checks (bundles, provenance, conflicts, evidence links)."""

from __future__ import annotations

from typing import Any

from .assertions import make_result


def check_mgi_bundle(assertion: dict[str, Any], params: dict[str, Any], tgt: Any) -> dict[str, Any]:
    bundle = tgt if isinstance(tgt, dict) else {}
    current = bundle.get("current", [])
    historical = bundle.get("historical", [])
    conflicts = bundle.get("open_conflicts", [])

    cur_texts = [str((e.get("fact") or {}).get("text", "")) for e in current]
    hist_texts = [str((e.get("fact") or {}).get("text", "")) for e in historical]
    cur_joined = "\n".join(cur_texts).lower()
    hist_joined = "\n".join(hist_texts).lower()

    if params.get("min_current") is not None and len(current) < int(params["min_current"]):
        return make_result(assertion, "FAIL", f"current={len(current)} < {params['min_current']}")
    if params.get("max_current") is not None and len(current) > int(params["max_current"]):
        return make_result(assertion, "FAIL", f"current={len(current)} > {params['max_current']}")
    if params.get("exact_current") is not None and len(current) != int(params["exact_current"]):
        return make_result(assertion, "FAIL", f"current={len(current)} != {params['exact_current']}")
    if params.get("min_historical") is not None and len(historical) < int(params["min_historical"]):
        return make_result(assertion, "FAIL", f"historical={len(historical)} < {params['min_historical']}")
    if params.get("exact_historical") is not None and len(historical) != int(params["exact_historical"]):
        return make_result(assertion, "FAIL", f"historical={len(historical)} != {params['exact_historical']}")
    if params.get("min_conflicts") is not None and len(conflicts) < int(params["min_conflicts"]):
        return make_result(assertion, "FAIL", f"open_conflicts={len(conflicts)} < {params['min_conflicts']}")

    missing_cur = [s for s in params.get("current_must_contain", []) if str(s).lower() not in cur_joined]
    forb_cur = [s for s in params.get("current_must_not_contain", []) if str(s).lower() in cur_joined]
    if missing_cur or forb_cur:
        return make_result(assertion, "FAIL", f"current missing={missing_cur}, forbidden={forb_cur}, texts={cur_texts[:4]}")

    missing_hist = [s for s in params.get("historical_must_contain", []) if str(s).lower() not in hist_joined]
    forb_hist = [s for s in params.get("historical_must_not_contain", []) if str(s).lower() in hist_joined]
    if missing_hist or forb_hist:
        return make_result(assertion, "FAIL", f"historical missing={missing_hist}, forbidden={forb_hist}, texts={hist_texts[:4]}")

    if params.get("top_current_contains"):
        needle = str(params["top_current_contains"]).lower()
        if not cur_texts or needle not in cur_texts[0].lower():
            return make_result(assertion, "FAIL", f"top current '{cur_texts[:1]}' missing '{needle}'")

    statuses = [str((e.get("provenance") or {}).get("epistemic_status", "")) for e in current]
    for st in params.get("require_epistemic_statuses", []):
        if st not in statuses:
            return make_result(assertion, "FAIL", f"missing epistemic status '{st}' in {statuses}")
    for st in params.get("forbid_epistemic_statuses", []):
        if st in statuses:
            return make_result(assertion, "FAIL", f"forbidden epistemic status '{st}' in {statuses}")

    return make_result(
        assertion,
        "PASS",
        f"current={len(current)}, historical={len(historical)}, open_conflicts={len(conflicts)}",
    )


def check_mgi_provenance(assertion: dict[str, Any], params: dict[str, Any], tgt: Any) -> dict[str, Any]:
    items = tgt.get("items", []) if isinstance(tgt, dict) else []
    sub = params.get("match_fact_contains")
    matched = []
    for it in items:
        ftxt = str((it.get("fact") or {}).get("text", ""))
        if sub is None or str(sub).lower() in ftxt.lower():
            matched.append(it)
    if params.get("min_matches") is not None and len(matched) < int(params["min_matches"]):
        return make_result(assertion, "FAIL", f"matched={len(matched)} < {params['min_matches']}")
    if params.get("exact_matches") is not None and len(matched) != int(params["exact_matches"]):
        return make_result(assertion, "FAIL", f"matched={len(matched)} != {params['exact_matches']}")
    if not matched:
        if params.get("exact_matches") == 0:
            return make_result(assertion, "PASS", "verified zero matching provenance items")
        return make_result(assertion, "FAIL", f"no provenance item matching '{sub}'")

    prov = matched[-1].get("provenance") or {}
    if params.get("epistemic_status") and prov.get("epistemic_status") != params["epistemic_status"]:
        return make_result(assertion, "FAIL", f"epistemic_status={prov.get('epistemic_status')} != {params['epistemic_status']}")
    if params.get("authority_tier") and prov.get("authority_tier") != params["authority_tier"]:
        return make_result(assertion, "FAIL", f"authority_tier={prov.get('authority_tier')} != {params['authority_tier']}")
    if params.get("legacy_unverified") is not None and bool(prov.get("legacy_unverified")) != bool(params["legacy_unverified"]):
        return make_result(assertion, "FAIL", f"legacy_unverified={prov.get('legacy_unverified')} != {params['legacy_unverified']}")
    for fld in params.get("require_non_null", []):
        if prov.get(fld) in (None, "", []):
            return make_result(assertion, "FAIL", f"provenance field '{fld}' missing/empty: {prov}")
    if params.get("max_confidence") is not None:
        conf = prov.get("confidence")
        if conf is None or float(conf) > float(params["max_confidence"]):
            return make_result(assertion, "FAIL", f"confidence={conf} > {params['max_confidence']}")
    if params.get("min_confidence") is not None:
        conf = prov.get("confidence")
        if conf is None or float(conf) < float(params["min_confidence"]):
            return make_result(assertion, "FAIL", f"confidence={conf} < {params['min_confidence']}")
    return make_result(
        assertion,
        "PASS",
        f"matches={len(matched)}, status={prov.get('epistemic_status')}, conf={prov.get('confidence')}",
    )


def check_mgi_conflicts(assertion: dict[str, Any], params: dict[str, Any], tgt: Any) -> dict[str, Any]:
    conflicts = tgt.get("conflicts", []) if isinstance(tgt, dict) else []
    if params.get("min_count") is not None and len(conflicts) < int(params["min_count"]):
        return make_result(assertion, "FAIL", f"conflicts={len(conflicts)} < {params['min_count']}")
    if params.get("exact_count") is not None and len(conflicts) != int(params["exact_count"]):
        return make_result(assertion, "FAIL", f"conflicts={len(conflicts)} != {params['exact_count']}")
    if params.get("require_reason_contains") and conflicts:
        needle = str(params["require_reason_contains"]).lower()
        if not any(needle in str(c.get("reason", "")).lower() for c in conflicts):
            return make_result(assertion, "FAIL", f"no conflict reason containing '{needle}'")
    return make_result(assertion, "PASS", f"open_conflicts={len(conflicts)}")


def check_mgi_links(assertion: dict[str, Any], params: dict[str, Any], tgt: Any) -> dict[str, Any]:
    links = tgt.get("links", []) if isinstance(tgt, dict) else []
    if params.get("min_links") is not None and len(links) < int(params["min_links"]):
        return make_result(assertion, "FAIL", f"links={len(links)} < {params['min_links']}")
    if params.get("require_relation"):
        rels = {str(l.get("relation", l.get("relation_kind", ""))) for l in links}
        if params["require_relation"] not in rels:
            return make_result(assertion, "FAIL", f"relation '{params['require_relation']}' not in {rels}")
    return make_result(assertion, "PASS", f"links={len(links)}")
