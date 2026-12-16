"""YAML scenario discovery and JSON-Schema validation."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import jsonschema
import yaml


def load_schema(schema_path: Path) -> dict[str, Any]:
    with schema_path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def validate_scenario(scenario: dict[str, Any], schema: dict[str, Any], source: Path | None = None) -> None:
    try:
        jsonschema.validate(instance=scenario, schema=schema)
    except jsonschema.ValidationError as exc:
        where = f" in {source}" if source else ""
        raise ValueError(f"invalid scenario{where}: {exc.message}") from exc


def load_scenarios(
    scenarios_dir: Path,
    schema_path: Path,
    suite: str | None = None,
    scenario_id: str | None = None,
    mode: str | None = None,
) -> list[dict[str, Any]]:
    schema = load_schema(schema_path)
    loaded: list[dict[str, Any]] = []
    seen_ids: set[str] = set()
    for path in sorted(scenarios_dir.rglob("*.yaml")):
        with path.open("r", encoding="utf-8") as handle:
            doc = yaml.safe_load(handle)
        if not isinstance(doc, dict):
            raise ValueError(f"scenario file {path} must define a YAML mapping")
        validate_scenario(doc, schema, path)
        sid = doc["id"]
        if sid in seen_ids:
            raise ValueError(f"duplicate scenario id '{sid}' at {path}")
        seen_ids.add(sid)
        doc["_source_path"] = str(path)
        if suite and doc["capability"] != suite:
            continue
        if scenario_id and sid != scenario_id:
            continue
        if mode and mode not in doc["modes"]:
            continue
        loaded.append(doc)
    loaded.sort(key=lambda s: s["id"])
    return loaded
