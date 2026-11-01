#!/usr/bin/env python3
"""Check the feature inventory against the extracted source lists and write REPORT.md.

Usage (from the kn-dev root):

    python3 inventory/gen/check.py              # draft mode: rule-3 gaps are warnings
    python3 inventory/gen/check.py --reviewed   # inventory decided: every row reviewed, rule 3 met
    python3 inventory/gen/check.py --strict     # Phase 0 gate: reviewed, and a planned suite no longer counts
    python3 inventory/gen/check.py --no-report

Joins `inventory/features.yaml` with `inventory/sources/*.json` and applies the check rules
in `inventory/README.md`:

1. Every item of an owned kind is owned by exactly one row (unowned = error, doubly owned =
   warning).
2. Every row has a decision; `drop`, `later` and `change` rows have a `why`.
3. Every `port` / `change` row has at least one test, or a notes line starting with
   `untestable:` saying why it cannot be tested black-box, or a notes line starting with
   `planned: <suite>/` naming the kn-acceptance suite that will cover it (warning; error with
   --reviewed; with --strict a planned suite no longer counts).
4. `usage` holds aggregate counts only (null or a non-negative integer per allowed key).
5. With --reviewed or --strict, every row has `decisionSource: reviewed`.

Tests may name kn-acceptance tests (`kn-acc:<suite>/<path>`), read from each suite README's
"Inventory rows" table by `extract_acceptance.py`. A table that names an unknown row is an
error; a table row the named feature row does not list under `tests` is a warning.

It also rejects malformed rows, `owns` / `tests` patterns that match nothing, test ids of a
non-test kind, and identifiers (emails, UUIDs) anywhere in the file.

Pattern syntax (`owns` and `tests`): an exact source id, or a glob where `*` matches any run of
characters (including `/`, spaces and `:`). No other character is special, so ids such as
`ui-route:/:tenantSlug/app [index]` are written as-is.

Notes conventions: a line starting with `finding:` is collected into the "Findings in today's
Kelta" section of the report; a line starting with `untestable:` satisfies rule 3; a line
`planned: <suite>/ — <what the test checks>` satisfies rule 3 until the Phase 0 gate.

Python 3.12 + PyYAML. Exit status 1 when there is at least one error, else 0.
"""

from __future__ import annotations

import argparse
import bisect
import json
import re
import sys
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from pathlib import Path

import yaml

INVENTORY = Path(__file__).resolve().parent.parent
SOURCES = INVENTORY / "sources"
FEATURES = INVENTORY / "features.yaml"
REPORT = INVENTORY / "REPORT.md"

OWNED_KINDS = [
    "endpoints",
    "system-collections",
    "tables",
    "ui-routes",
    "flow-handlers",
    "scheduled-jobs",
    "nats-subjects",
    "mcp-tools",
    "cli-commands",
]
TEST_KINDS = ["e2e-tests", "e2e-specs", "harness-tests", "router-goldens", "ci-scripts", "acceptance-tests"]
OPTIONAL_KINDS = {"acceptance-tests"}  # absent until kn-acceptance suites record their rows
SUITES = ["api", "authz", "identity", "platform", "modules", "ui", "scripts", "migration",
          "metadata-contract", "ui-runtime"]  # kn-acceptance suites (ROADMAP → Acceptance oracle)
PLANNED_RE = re.compile(r"^planned:\s*([a-z-]+)/(?:\s|$)")

AREAS = [
    "core.metadata", "core.settings", "core.storage", "core.query", "core.formula",
    "core.authz", "core.identity-data", "core.flows", "core.approvals", "core.scripts",
    "core.events", "core.audit", "core.tenancy", "core.search", "core.ui-meta",
    "core.modules", "edge", "identity", "notify", "files", "ai", "mcp", "observability",
    "webhooks", "billing", "telehealth", "alerting", "support", "campaigns", "analytics",
    "documents", "scim", "environments", "dataops", "external-data", "shell", "cli", "sdk",
    "platform-ops",
]
REPOS = {
    "kn-core", "kn-edge", "kn-identity", "kn-notify", "kn-files", "kn-ai", "kn-mcp",
    "kn-observability", "kn-webhooks", "kn-billing", "kn-telehealth", "kn-alerting",
    "kn-support", "kn-campaigns", "kn-analytics", "kn-documents", "kn-scim",
    "kn-environments", "kn-dataops", "kn-external-data", "kn-shell", "kn-cli",
    "kn-sdk-web", "kn-sdk-rust", "kn-protocol", "kn-acceptance", "kn-dev",
}
DECISIONS = ["port", "change", "drop", "later"]
STATUSES = ["complete", "partial", "stub", "planned"]
DECISION_SOURCES = {"draft", "reviewed"}
USAGE_KEYS = {"requests30d", "tenantsUsing", "rowCount"}
ROW_KEYS = [
    "id", "name", "area", "decision", "decisionSource", "why", "target", "status", "owns",
    "usage", "docs", "tests", "notes",
]
REQUIRED_KEYS = {"id", "name", "area", "decision", "decisionSource", "target", "status", "owns",
                 "usage", "docs", "tests", "notes"}
STATUS_EMOJI = {"✅": "complete", "🟡": "partial", "⚪": "planned", "🔴": "stub"}
ID_RE = re.compile(r"^[a-z0-9-]+(\.[a-z0-9-]+)+$")
IDENTIFIER_RES = [
    ("email address", re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]{2,}")),
    ("UUID", re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")),
]


# --------------------------------------------------------------------------- sources


@dataclass
class Sources:
    kind_of: dict[str, str] = field(default_factory=dict)       # id -> kind
    items: dict[str, dict] = field(default_factory=dict)        # id -> item
    by_kind: dict[str, list[str]] = field(default_factory=dict)  # kind -> sorted ids
    all_ids: list[str] = field(default_factory=list)            # sorted
    meta: dict[str, dict] = field(default_factory=dict)
    doc_files: set[str] = field(default_factory=set)
    errors: list[str] = field(default_factory=list)


def load_sources() -> Sources:
    src = Sources()
    for path in sorted(SOURCES.glob("*.json")):
        if path.name.startswith("_"):
            src.meta[path.stem] = json.loads(path.read_text())
            continue
        kind = path.stem
        ids = []
        for item in json.loads(path.read_text()):
            item_id = item["id"]
            if item_id in src.kind_of:
                src.errors.append(f"source id `{item_id}` appears in both {src.kind_of[item_id]} and {kind}")
                continue
            src.kind_of[item_id] = kind
            src.items[item_id] = item
            ids.append(item_id)
        src.by_kind[kind] = sorted(ids)
    src.all_ids = sorted(src.kind_of)
    src.doc_files = {src.items[i]["file"] for i in src.by_kind.get("docs", [])}
    for kind in OWNED_KINDS + TEST_KINDS:
        if kind not in src.by_kind and kind not in OPTIONAL_KINDS:
            src.errors.append(f"source kind `{kind}` is missing from {SOURCES}")
    return src


class Matcher:
    """Resolves exact ids and `*` globs against the sorted id list.

    A pattern that is itself an existing id matches only that id: some ids carry a literal `*`
    (`ui-route:*`, `ui-route:/:tenantSlug/*`, `endpoint:worker:GET /api/files/**`), and owning
    one of them must not own every sibling.
    """

    def __init__(self, ids: list[str]):
        self.ids = ids
        self.id_set = set(ids)
        self.cache: dict[str, list[str]] = {}

    def resolve(self, pattern: str) -> list[str]:
        if pattern in self.cache:
            return self.cache[pattern]
        if "*" not in pattern or pattern in self.id_set:
            result = [pattern] if pattern in self.id_set else []
        else:
            prefix = pattern.split("*", 1)[0]
            regex = re.compile("^" + ".*".join(re.escape(p) for p in pattern.split("*")) + "$", re.S)
            start = bisect.bisect_left(self.ids, prefix)
            result = []
            for item_id in self.ids[start:]:
                if not item_id.startswith(prefix):
                    break
                if regex.match(item_id):
                    result.append(item_id)
        self.cache[pattern] = result
        return result


# --------------------------------------------------------------------------- rows


@dataclass
class Row:
    raw: dict
    index: int
    owned: dict[str, list[str]] = field(default_factory=lambda: defaultdict(list))  # kind -> ids
    test_ids: dict[str, list[str]] = field(default_factory=lambda: defaultdict(list))  # kind -> ids
    findings: list[str] = field(default_factory=list)
    untestable: str | None = None
    planned: list[str] = field(default_factory=list)  # kn-acceptance suites named by `planned:`

    @property
    def id(self) -> str:
        return str(self.raw.get("id") or f"<row #{self.index}>")

    @property
    def area(self) -> str:
        return str(self.raw.get("area") or "?")

    @property
    def decision(self) -> str:
        return str(self.raw.get("decision") or "?")

    @property
    def status(self) -> str:
        return str(self.raw.get("status") or "?")

    @property
    def phase(self):
        target = self.raw.get("target") or {}
        return target.get("phase") if isinstance(target, dict) else None

    @property
    def repo(self):
        target = self.raw.get("target") or {}
        return target.get("repo") if isinstance(target, dict) else None

    @property
    def tested(self) -> bool:
        return any(self.test_ids.values())

    @property
    def needs_test(self) -> bool:
        return self.decision in ("port", "change")


@dataclass
class Result:
    errors: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    unowned: dict[str, list[str]] = field(default_factory=dict)
    doubly: dict[str, list[tuple[str, list[str]]]] = field(default_factory=dict)
    untested: list[Row] = field(default_factory=list)
    untestable: list[Row] = field(default_factory=list)
    planned: list[Row] = field(default_factory=list)


def notes_lines(notes) -> list[str]:
    if not notes:
        return []
    return [line.strip() for line in str(notes).splitlines() if line.strip()]


def check(rows_raw, src: Sources, strict: bool, text: str, reviewed: bool = False) -> tuple[list[Row], Result]:
    reviewed = reviewed or strict
    res = Result()
    res.errors.extend(src.errors)
    matcher = Matcher(src.all_ids)

    for label, regex in IDENTIFIER_RES:
        for m in regex.finditer(text):
            line = text.count("\n", 0, m.start()) + 1
            res.errors.append(f"features.yaml:{line}: looks like an identifier ({label}) — rule 0 forbids them")

    if not isinstance(rows_raw, list):
        res.errors.append("features.yaml must be a YAML list of rows")
        return [], res

    rows: list[Row] = []
    seen_ids: dict[str, int] = {}
    owners: dict[str, list[str]] = defaultdict(list)  # owned-kind item id -> row ids

    for index, raw in enumerate(rows_raw, start=1):
        if not isinstance(raw, dict):
            res.errors.append(f"row #{index}: not a mapping")
            continue
        row = Row(raw=raw, index=index)
        rows.append(row)
        rid = row.id
        where = f"row `{rid}`"

        # --- schema
        missing = REQUIRED_KEYS - raw.keys()
        if missing:
            res.errors.append(f"{where}: missing keys {sorted(missing)}")
        unknown = set(raw.keys()) - set(ROW_KEYS)
        if unknown:
            res.errors.append(f"{where}: unknown keys {sorted(unknown)}")
        if not ID_RE.match(rid):
            res.errors.append(f"{where}: id must be dotted lowercase kebab segments")
        if rid in seen_ids:
            res.errors.append(f"{where}: duplicate id (also row #{seen_ids[rid]})")
        seen_ids[rid] = index
        if row.area not in AREAS:
            res.errors.append(f"{where}: unknown area `{row.area}`")
        elif not rid.startswith(row.area + "."):
            res.errors.append(f"{where}: id is not prefixed by its area `{row.area}.`")
        if not str(raw.get("name") or "").strip():
            res.errors.append(f"{where}: empty name")

        # --- rule 2: decision + why
        decision = raw.get("decision")
        if decision not in DECISIONS:
            res.errors.append(f"{where}: decision must be one of {DECISIONS} (got {decision!r})")
        if raw.get("decisionSource") not in DECISION_SOURCES:
            res.errors.append(f"{where}: decisionSource must be one of {sorted(DECISION_SOURCES)}")
        elif reviewed and raw.get("decisionSource") != "reviewed":
            res.errors.append(f"{where}: decision not reviewed yet (decisionSource: {raw.get('decisionSource')})")
        if decision in ("drop", "later", "change") and not str(raw.get("why") or "").strip():
            res.errors.append(f"{where}: `{decision}` needs a why")
        if raw.get("status") not in STATUSES:
            res.errors.append(f"{where}: status must be one of {STATUSES} (got {raw.get('status')!r})")

        # --- target
        target = raw.get("target")
        if not isinstance(target, dict) or set(target.keys()) != {"repo", "phase"}:
            res.errors.append(f"{where}: target must be {{repo, phase}}")
        else:
            repo, phase = target.get("repo"), target.get("phase")
            if repo is not None and repo not in REPOS:
                res.errors.append(f"{where}: unknown target repo `{repo}`")
            if repo is None and decision != "drop":
                res.errors.append(f"{where}: target.repo may be null only on a drop row")
            if phase is None:
                if decision in ("port", "change"):
                    res.errors.append(f"{where}: port/change rows need a target phase")
            elif not isinstance(phase, int) or isinstance(phase, bool) or not 0 <= phase <= 8:
                res.errors.append(f"{where}: target.phase must be an integer 0–8 or null")

        # --- rule 4: usage aggregate only
        usage = raw.get("usage")
        if not isinstance(usage, dict):
            res.errors.append(f"{where}: usage must be a mapping of aggregate counts")
        else:
            for key, value in usage.items():
                if key not in USAGE_KEYS:
                    res.errors.append(f"{where}: usage key `{key}` not allowed (aggregate keys only: {sorted(USAGE_KEYS)})")
                elif value is not None and (not isinstance(value, int) or isinstance(value, bool) or value < 0):
                    res.errors.append(f"{where}: usage.{key} must be null or a non-negative integer")

        # --- owns
        owns = raw.get("owns") or []
        if not isinstance(owns, list):
            res.errors.append(f"{where}: owns must be a list")
            owns = []
        for pattern in owns:
            if not isinstance(pattern, str):
                res.errors.append(f"{where}: owns entry {pattern!r} is not a string")
                continue
            hits = matcher.resolve(pattern)
            if not hits:
                what = "glob matches nothing" if "*" in pattern else "unknown id"
                res.errors.append(f"{where}: owns `{pattern}` — {what}")
                continue
            for item_id in hits:
                kind = src.kind_of[item_id]
                if kind in TEST_KINDS:
                    res.errors.append(f"{where}: owns `{pattern}` resolves to test item `{item_id}` — list it under tests")
                    continue
                if item_id not in row.owned[kind]:
                    row.owned[kind].append(item_id)
                    if kind in OWNED_KINDS:
                        owners[item_id].append(rid)

        # --- tests
        tests = raw.get("tests") or []
        if not isinstance(tests, list):
            res.errors.append(f"{where}: tests must be a list")
            tests = []
        for pattern in tests:
            if not isinstance(pattern, str):
                res.errors.append(f"{where}: tests entry {pattern!r} is not a string")
                continue
            hits = matcher.resolve(pattern)
            if not hits:
                res.errors.append(f"{where}: unknown test id `{pattern}`" if "*" not in pattern
                                  else f"{where}: test glob `{pattern}` matches nothing")
                continue
            for item_id in hits:
                kind = src.kind_of[item_id]
                if kind not in TEST_KINDS:
                    res.errors.append(f"{where}: tests `{pattern}` resolves to non-test item `{item_id}` ({kind})")
                    continue
                if item_id not in row.test_ids[kind]:
                    row.test_ids[kind].append(item_id)

        # --- docs
        docs = raw.get("docs") or []
        if not isinstance(docs, list):
            res.errors.append(f"{where}: docs must be a list")
            docs = []
        for doc in docs:
            if doc not in src.doc_files:
                res.warnings.append(f"{where}: doc `{doc}` is not in sources/docs.json")

        # --- notes
        for line in notes_lines(raw.get("notes")):
            low = line.lower()
            if low.startswith("finding:"):
                row.findings.append(line.split(":", 1)[1].strip())
            elif low.startswith("untestable:"):
                row.untestable = line.split(":", 1)[1].strip()
            elif low.startswith("planned:"):
                m = PLANNED_RE.match(low)
                if not m or m.group(1) not in SUITES:
                    res.errors.append(f"{where}: `{line}` must start `planned: <suite>/`, suite one of {SUITES}")
                else:
                    row.planned.append(m.group(1))

        # --- status vs owned status rows
        status_rows = row.owned.get("status-rows", [])
        if status_rows and raw.get("status") in STATUSES:
            expected = {STATUS_EMOJI.get(src.items[s].get("status"), "?") for s in status_rows}
            if raw.get("status") not in expected:
                res.warnings.append(
                    f"{where}: status `{raw.get('status')}` disagrees with its status.md row(s) "
                    f"({', '.join(sorted(expected))})")

        # --- rule 3
        if row.needs_test and not row.tested:
            if row.untestable:
                res.untestable.append(row)
            elif row.planned and not strict:
                res.planned.append(row)
            else:
                res.untested.append(row)

    # --- rule 1: ownership of owned kinds
    for kind in OWNED_KINDS:
        unowned = [i for i in src.by_kind.get(kind, []) if not owners.get(i)]
        doubly = [(i, owners[i]) for i in src.by_kind.get(kind, []) if len(owners.get(i, [])) > 1]
        res.unowned[kind] = unowned
        res.doubly[kind] = doubly
        for item_id in unowned:
            res.errors.append(f"unowned {kind} item `{item_id}`")
        for item_id, row_ids in doubly:
            res.warnings.append(f"{kind} item `{item_id}` is owned by {len(row_ids)} rows: {', '.join(row_ids)}")

    referenced_status = {s for r in rows for s in r.owned.get("status-rows", [])}
    for status_id in src.by_kind.get("status-rows", []):
        if status_id not in referenced_status:
            res.warnings.append(f"status.md row `{status_id}` is referenced by no feature row")

    # kn-acceptance tables: every named row exists and lists the test
    by_row = {r.id: r for r in rows}
    for test_id in src.by_kind.get("acceptance-tests", []):
        for rid in src.items[test_id].get("rows") or []:
            row = by_row.get(rid)
            if row is None:
                res.errors.append(f"acceptance test `{test_id}` names unknown row `{rid}`")
            elif test_id not in row.test_ids.get("acceptance-tests", []):
                res.warnings.append(f"acceptance test `{test_id}` names row `{rid}`, whose tests do not list it "
                                    "(extract_acceptance.py --sync-features)")

    for row in res.untested:
        message = (f"row `{row.id}` ({row.decision}) has no test and no `untestable:` reason"
                   + ("" if strict or row.planned else " or `planned:` suite"))
        (res.errors if reviewed else res.warnings).append(message)

    return rows, res


# --------------------------------------------------------------------------- report


def pct(n: int, d: int) -> str:
    return "—" if d == 0 else f"{100 * n / d:.0f}%"


def md_escape(text: str) -> str:
    return str(text).replace("|", "\\|")


def short(text: str, limit: int = 140) -> str:
    text = " ".join(str(text).split())
    return text if len(text) <= limit else text[: limit - 1] + "…"


def write_report(rows: list[Row], res: Result, src: Sources, strict: bool, reviewed: bool = False) -> str:
    out: list[str] = []
    w = out.append
    ref = {k: v.get("refSha") for k, v in src.meta.items()}
    decisions = Counter(r.decision for r in rows)
    needs = [r for r in rows if r.needs_test]
    tested = [r for r in needs if r.tested]

    w("# Feature inventory report")
    w("")
    w("Generated by `inventory/gen/check.py` from `inventory/features.yaml` and "
      "`inventory/sources/`. Do not edit by hand; rerun the checker.")
    w("")
    w(f"- Reference SHA: backend `{ref.get('_meta_backend')}`, frontend `{ref.get('_meta_frontend')}`"
      + (f" · kn-acceptance `{ref.get('_meta_acceptance')}`" if "_meta_acceptance" in ref else ""))
    w(f"- Mode: {'strict (Phase 0 gate)' if strict else 'reviewed' if reviewed else 'draft'} · "
      f"result: **{'FAIL' if res.errors else 'PASS'}** — {len(res.errors)} errors, {len(res.warnings)} warnings")
    w("")

    w("## Totals")
    w("")
    w(f"- Feature rows: **{len(rows)}**")
    w("- Decisions: " + ", ".join(f"{d} {decisions.get(d, 0)}" for d in DECISIONS)
      + " · decision source: " + ", ".join(f"{k} {v}" for k, v in sorted(Counter(
          str(r.raw.get('decisionSource')) for r in rows).items())))
    w("- Status: " + ", ".join(f"{s} {Counter(r.status for r in rows).get(s, 0)}" for s in STATUSES))
    w(f"- Test coverage: **{len(tested)} / {len(needs)} port/change rows ({pct(len(tested), len(needs))})** "
      f"have at least one test; {len(res.untestable)} more state why they cannot be tested black-box; "
      f"{len(res.planned)} name the kn-acceptance suite that will cover them; {len(res.untested)} have none of these")
    w("")
    w("| Owned kind | Items | Owned | Unowned | Doubly owned |")
    w("|---|---:|---:|---:|---:|")
    for kind in OWNED_KINDS:
        total = len(src.by_kind.get(kind, []))
        un = len(res.unowned.get(kind, []))
        w(f"| {kind} | {total} | {total - un} | {un} | {len(res.doubly.get(kind, []))} |")
    w("")
    w("Reference kinds (optional in `owns`; listed for traceability, no ownership rule):")
    w("")
    w("| Kind | Items | Referenced by a row |")
    w("|---|---:|---:|")
    for kind in sorted(src.by_kind):
        if kind in OWNED_KINDS or kind in TEST_KINDS:
            continue
        ids = src.by_kind[kind]
        ref_ids = {i for r in rows for i in r.owned.get(kind, [])}
        if kind == "docs":  # rows cite docs by path in `docs`, not by id in `owns`
            cited = {d for r in rows for d in (r.raw.get("docs") or [])}
            ref_ids |= {i for i in ids if src.items[i].get("file") in cited}
        w(f"| {kind} | {len(ids)} | {len(ref_ids)} ({pct(len(ref_ids), len(ids))}) |")
    w("")
    w("Test kinds linked from `tests`:")
    w("")
    w("| Kind | Items | Linked by a row |")
    w("|---|---:|---:|")
    for kind in TEST_KINDS:
        ids = src.by_kind.get(kind, [])
        linked = {i for r in rows for i in r.test_ids.get(kind, [])}
        if kind == "e2e-specs":  # a spec counts as linked when any of its tests is
            linked_tests = {i for r in rows for i in r.test_ids.get("e2e-tests", [])}
            linked |= {"e2e-spec:" + t[len("e2e:"):].split(" \u203a ", 1)[0] for t in linked_tests}
            linked &= set(ids)
        w(f"| {kind} | {len(ids)} | {len(linked)} ({pct(len(linked), len(ids))}) |")
    w("")

    w("## Per area")
    w("")
    w("| Area | Rows | port | change | drop | later | port/change tested |")
    w("|---|---:|---:|---:|---:|---:|---:|")
    by_area: dict[str, list[Row]] = defaultdict(list)
    for r in rows:
        by_area[r.area].append(r)
    for area in [a for a in AREAS if a in by_area] + sorted(set(by_area) - set(AREAS)):
        rs = by_area[area]
        c = Counter(r.decision for r in rs)
        n = [r for r in rs if r.needs_test]
        t = [r for r in n if r.tested]
        w(f"| {area} | {len(rs)} | {c.get('port', 0)} | {c.get('change', 0)} | {c.get('drop', 0)} | "
          f"{c.get('later', 0)} | {len(t)}/{len(n)} ({pct(len(t), len(n))}) |")
    w("")

    w("## Per target phase")
    w("")
    w("| Phase | Rows | port | change | later | Repos |")
    w("|---|---:|---:|---:|---:|---|")
    by_phase: dict[str, list[Row]] = defaultdict(list)
    for r in rows:
        by_phase["—" if r.phase is None else str(r.phase)].append(r)
    for phase in sorted(by_phase, key=lambda p: (p == "—", p)):
        rs = by_phase[phase]
        c = Counter(r.decision for r in rs)
        repos = Counter(str(r.repo) for r in rs)
        w(f"| {phase} | {len(rs)} | {c.get('port', 0)} | {c.get('change', 0)} | {c.get('later', 0)} | "
          + ", ".join(f"{k} {v}" for k, v in sorted(repos.items(), key=lambda kv: (-kv[1], kv[0]))) + " |")
    w("")

    w("## Decisions other than port")
    w("")
    for decision in ("drop", "later", "change"):
        rs = [r for r in rows if r.decision == decision]
        w(f"### {decision} ({len(rs)})")
        w("")
        w("| Row | Name | Why |")
        w("|---|---|---|")
        for r in sorted(rs, key=lambda r: r.id):
            w(f"| `{r.id}` | {md_escape(r.raw.get('name', ''))} | {md_escape(short(r.raw.get('why', ''), 220))} |")
        w("")

    w("## Failures")
    w("")
    w(f"### Errors ({len(res.errors)})")
    w("")
    w("\n".join(f"- {e}" for e in res.errors) if res.errors else "None.")
    w("")
    w(f"### Warnings ({len(res.warnings)})")
    w("")
    w("\n".join(f"- {e}" for e in res.warnings) if res.warnings else "None.")
    w("")

    w("## Oracle-hardening backlog")
    w("")
    backlog = res.untested + res.planned
    w(f"`port` / `change` rows with no linked test ({len(backlog)}: {len(res.planned)} with a planned "
      f"suite, {len(res.untested)} with none). Each needs a `kn-acceptance` test that passes on today's "
      "Kelta, or an `untestable:` reason, before the Phase 0 gate (`check.py --strict`).")
    w("")
    suites = Counter(s for r in res.planned for s in r.planned)
    if suites:
        w("| Planned suite | Rows |")
        w("|---|---:|")
        for suite in SUITES:
            if suites.get(suite):
                w(f"| `{suite}/` | {suites[suite]} |")
        w("")
    w("| Row | Area | Phase | Status | Planned suite | Owned endpoints | Owned UI routes |")
    w("|---|---|---:|---|---|---:|---:|")
    for r in sorted(backlog, key=lambda r: (str(r.phase), r.area, r.id)):
        planned = ", ".join(f"`{p}/`" for p in r.planned) or "—"
        w(f"| `{r.id}` | {r.area} | {r.phase} | {r.status} | {planned} | {len(r.owned.get('endpoints', []))} | "
          f"{len(r.owned.get('ui-routes', []))} |")
    w("")
    w(f"Rows that state why they cannot be tested black-box ({len(res.untestable)}):")
    w("")
    for r in sorted(res.untestable, key=lambda r: r.id):
        w(f"- `{r.id}` — {short(r.untestable or '', 200)}")
    w("")

    no_ui_no_test = [r for r in rows if r.needs_test and r.owned.get("endpoints")
                     and not r.owned.get("ui-routes") and not r.tested]
    w("### Endpoints with no UI route and no test")
    w("")
    w(f"{len(no_ui_no_test)} port/change rows own endpoints but no UI route and have no test "
      f"({sum(len(r.owned['endpoints']) for r in no_ui_no_test)} endpoints). Only an API client or "
      "another service reaches them, and nothing would notice a regression.")
    w("")
    for r in sorted(no_ui_no_test, key=lambda r: r.id):
        eps = r.owned["endpoints"]
        sample = ", ".join(
            f"gateway route `{e.split(':', 2)[-1]}`" if e.startswith("route:") else f"`{e.split(':', 2)[-1]}`"
            for e in eps[:3])
        w(f"- `{r.id}` ({len(eps)}): {sample}{' …' if len(eps) > 3 else ''}")
    w("")

    w("## Findings in today's Kelta")
    w("")
    w("Collected from `finding:` lines in row notes. Each is a candidate bug fix in the reference "
      "repo (generic, no identifiers) or a deliberate change in Kelta Next.")
    w("")
    any_finding = False
    for area in AREAS:
        area_rows = [r for r in by_area.get(area, []) if r.findings]
        if not area_rows:
            continue
        any_finding = True
        w(f"### {area}")
        w("")
        for r in sorted(area_rows, key=lambda r: r.id):
            for finding in r.findings:
                w(f"- `{r.id}`: {finding}")
        w("")
    if not any_finding:
        w("None recorded.")
        w("")

    w("## Source signals")
    w("")
    w("Computed from `sources/` alone, independent of the rows:")
    w("")
    quotas = [src.items[i] for i in src.by_kind.get("quotas", [])]
    unused_quotas = [q["key"] for q in quotas if not q.get("referencedIn")]
    w(f"- Quotas defined in `TenantTierQuotas` but read nowhere else: {', '.join(f'`{q}`' for q in unused_quotas) or 'none'}.")
    subjects = [src.items[i] for i in src.by_kind.get("nats-subjects", [])
                if src.items[i].get("type") == "subject-family"]
    pub_only = [s["family"] for s in subjects if "publish" in (s.get("roles") or [])
                and not any(x.startswith("subscribe") for x in (s.get("roles") or []))]
    sub_only = [s["family"] for s in subjects if "subscribe" in (s.get("roles") or [])
                and "publish" not in (s.get("roles") or [])]
    w(f"- NATS subject families published with no in-repo subscriber: {', '.join(f'`{s}`' for s in pub_only) or 'none'}.")
    w(f"- NATS subject families subscribed with no in-repo publisher: {', '.join(f'`{s}`' for s in sub_only) or 'none'}.")
    handlers = [src.items[i] for i in src.by_kind.get("flow-handlers", [])]
    retired = [h["id"].split(":", 1)[1] for h in handlers if h.get("retiredPerFlowsDoc")]
    w(f"- Flow handlers still registered but retired per `flows.md`: {', '.join(f'`{h}`' for h in retired) or 'none'}.")
    e2e = [src.items[i] for i in src.by_kind.get("e2e-tests", [])]
    conditional = [t for t in e2e if t.get("skip") == "conditional"]
    w(f"- e2e tests with a conditional skip (env-gated, may not run in CI): {len(conditional)} of {len(e2e)}.")
    testids = [src.items[i] for i in src.by_kind.get("testids", [])]
    missing = [t["value"] for t in testids if t.get("foundInUi") == "none"]
    w(f"- e2e `data-testid`s not found in the UI source: {len(missing)} ({', '.join(f'`{m}`' for m in missing[:8])}).")
    internal = [i for i in src.by_kind.get("endpoints", [])
                if src.items[i].get("type") == "endpoint" and not src.items[i].get("publicIndex")]
    w(f"- Endpoints outside the public endpoint index (internal or framework-inferred): {len(internal)}.")
    w("")
    return "\n".join(out) + "\n"


# --------------------------------------------------------------------------- main


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--reviewed", action="store_true",
                        help="inventory decided: every row reviewed; rule-3 gaps (no test, reason or planned suite) are errors")
    parser.add_argument("--strict", action="store_true",
                        help="Phase 0 gate: --reviewed, and a planned suite no longer satisfies rule 3")
    parser.add_argument("--no-report", action="store_true", help="do not write REPORT.md")
    parser.add_argument("--quiet", action="store_true", help="print only the summary line")
    args = parser.parse_args()

    src = load_sources()
    if not FEATURES.exists():
        print(f"error: {FEATURES} does not exist", file=sys.stderr)
        return 1
    text = FEATURES.read_text()
    try:
        rows_raw = yaml.safe_load(text)
    except yaml.YAMLError as exc:
        print(f"error: features.yaml does not parse: {exc}", file=sys.stderr)
        return 1

    rows, res = check(rows_raw, src, args.strict, text, args.reviewed)
    if not args.no_report:
        REPORT.write_text(write_report(rows, res, src, args.strict, args.reviewed))

    if not args.quiet:
        for message in res.errors:
            print(f"ERROR   {message}")
        for message in res.warnings:
            print(f"warning {message}")
    needs = [r for r in rows if r.needs_test]
    tested = [r for r in needs if r.tested]
    unowned = sum(len(v) for v in res.unowned.values())
    print(f"{len(rows)} rows · {unowned} unowned owned-kind items · "
          f"{len(tested)}/{len(needs)} port/change rows tested · "
          f"{len(res.errors)} errors · {len(res.warnings)} warnings"
          + ("" if args.no_report else f" · wrote {REPORT.relative_to(INVENTORY.parent)}"))
    return 1 if res.errors else 0


if __name__ == "__main__":
    sys.exit(main())
