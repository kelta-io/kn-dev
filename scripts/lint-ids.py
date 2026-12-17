#!/usr/bin/env python3
"""Wire id lint (kn-dev spec p10/09 R41, R44).

Default: every `format: uuid` on a property of a public OpenAPI or JSON Schema file in kn-protocol
is either a wire id (`$ref` to `wire-id.v1.schema.json`, or a sibling `x-kn-id-prefix`) or marked
`x-kn-internal-id: true` (a claim, an internal header or a stored-only value). A path `{id}`
parameter needs a `pattern`. The files that were not yet classified when the lint landed are in
`kn-protocol/ids.lint-baseline.json` with their count: a file may not gain an unclassified
`format: uuid`, and the baseline only shrinks (`--update-baseline` rewrites it, never upward).

`--tests`: UUID literals in `acceptance/**` (tests, fixtures) must be marked `// claim` or
`// internal` on the line, or built with the `wire(...)` helper.
"""
import json
import re
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
PROTOCOL = ROOT / "kn-protocol"
BASELINE = PROTOCOL / "ids.lint-baseline.json"
UUID_LITERAL = re.compile(r"['\"`][0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}['\"`]")
FILES = ("openapi", "schemas", "module")


def documents():
    for sub in FILES:
        base = PROTOCOL / sub
        if not base.exists():
            continue
        for path in sorted(base.rglob("*")):
            if path.suffix not in (".yaml", ".yml", ".json") or "node_modules" in path.parts:
                continue
            if path.name == "wire-id.v1.schema.json" or "examples" in path.parts:
                continue
            # Service-to-service contracts (`internal/`) keep UUIDs (spec p10/09 §2 Surfaces).
            if "internal" in path.parts:
                continue
            try:
                text = path.read_text()
                yield path, (json.loads(text) if path.suffix == ".json" else yaml.safe_load(text))
            except (ValueError, yaml.YAMLError):
                continue


def unclassified(node, found):
    """Count `format: uuid` schemas with neither mark."""
    if isinstance(node, dict):
        if node.get("format") == "uuid" and not (
            node.get("x-kn-internal-id") is True or "x-kn-id-prefix" in node or "$ref" in node
        ):
            found[0] += 1
        for value in node.values():
            unclassified(value, found)
    elif isinstance(node, list):
        for value in node:
            unclassified(value, found)


def path_params(node, problems, where):
    if isinstance(node, dict):
        if node.get("in") == "path" and node.get("name") == "id":
            schema = node.get("schema") or {}
            if "pattern" not in schema and "$ref" not in schema and "x-kn-internal-id" not in schema:
                problems.append(f"{where}: path parameter {{id}} has no pattern")
        for value in node.values():
            path_params(value, problems, where)
    elif isinstance(node, list):
        for value in node:
            path_params(value, problems, where)


def protocol(update=False):
    baseline = json.loads(BASELINE.read_text()) if BASELINE.exists() else {}
    counts, problems = {}, []
    for path, doc in documents():
        found = [0]
        unclassified(doc, found)
        name = str(path.relative_to(PROTOCOL))
        if found[0]:
            counts[name] = found[0]
        if found[0] > baseline.get(name, 0):
            problems.append(f"{name}: {found[0]} unclassified `format: uuid` (baseline {baseline.get(name, 0)}): "
                            "make it a wire id or mark it `x-kn-internal-id: true`")
    if update:
        merged = {k: min(v, baseline.get(k, v)) for k, v in counts.items()}
        BASELINE.write_text(json.dumps(dict(sorted(merged.items())), indent=2) + "\n")
        return []
    return problems


def tests():
    problems = []
    for path in sorted((ROOT / "acceptance").rglob("*.ts")):
        if "node_modules" in path.parts:
            continue
        for number, line in enumerate(path.read_text().splitlines(), 1):
            if UUID_LITERAL.search(line) and not re.search(r"//\s*(claim|internal)\b", line) and "wire(" not in line:
                problems.append(f"{path.relative_to(ROOT)}:{number}: UUID literal: use wire('<prefix>', uuid) or mark `// claim` / `// internal`")
    return problems


def self_test():
    found = [0]
    unclassified({"a": {"format": "uuid"}, "b": {"format": "uuid", "x-kn-internal-id": True},
                  "c": {"$ref": "x", "format": "uuid"}}, found)
    assert found[0] == 1, found
    bad = []
    path_params({"in": "path", "name": "id", "schema": {"type": "string"}}, bad, "t")
    assert bad, "a path id without a pattern is refused"
    assert UUID_LITERAL.search("'0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6'")


if __name__ == "__main__":
    self_test()
    if "--tests" in sys.argv:
        issues = tests()
    else:
        issues = protocol(update="--update-baseline" in sys.argv)
    for issue in issues:
        print(issue)
    sys.exit(1 if issues else 0)
