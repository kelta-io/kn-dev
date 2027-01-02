#!/usr/bin/env python3
"""Cumulative phase parity reports, generated, never hand-kept (spec p1/12 and p2/39).

Usage (from the kn-dev root):

    python3 inventory/gen/parity.py                  # write reports/p1-parity.md
    python3 inventory/gen/parity.py --check          # exit 1 when the committed report differs
    python3 inventory/gen/parity.py --check --exit   # also exit 1 unless Phase 1's Exit holds (R27)
    python3 inventory/gen/parity.py --phase 2 --check --exit  # cumulative Phase 1+2 report

--phase n selects reports/p<n>-{gate,acceptance-tests,acceptance-meta,parity} inputs/output,
rows with target.phase <= n, and client-visible changes from specs/p1 through specs/p<n>.
Missing later-phase inputs never fall back to Phase 1. Phase 1's frozen report stays byte-stable.

--phase 6 (parity v6, spec p6/11 C13) is not cumulative and reads gate groups: the `target.phase: 6`
rows, the visible changes of specs/p6 only, a link to reports/p5-parity.md, `acceptance/gate/p6.yaml`
and every committed reports/p6-<group>-gate.json, each checked against its group's current hash
(`acceptance/gate/lib/list.mjs` `groupHash`). A row's groups are those whose entries run its mapped
tests (a reported group: one of its gate cases maps to the row; a group without a report: one of its
slices names the row in specs/p6). A row is `pending` while one of its groups has not exited.
`--exit-groups` (what CI runs) checks every committed group's exit: it passed, its needs passed at
their current hashes, and reports/p5-gate.json passed on the same platform (`scripts/distribution.py`
`platform_hash` at phase 5 of both distribution.yaml files, found in git history by their sha256;
Q1). `--exit` also closes Phase 6: every group exited, and no row is pending, red or untested.

--phase 9 (parity v9, spec p9/14 R10, C12) is not cumulative and not grouped: the `target.phase: 9`
rows, the visible changes of specs/p9 only, a link to reports/p5-parity.md, and reports/p9-gate.json
with its frozen mapping (reports/p9-acceptance-tests.json and p9-acceptance-meta.json). The list is
read at the evidence's tests commit (`git show <commits.knDev>:acceptance/gate/p9.yaml`), never from
the working tree, and its hash must be the bound runs', so a later count change does not invalidate
the exit. reports/releases/ is never read. `--exit` also needs a committed passing Phase 5 report of
the same phase-5 platform hash (R4).

Phase 5 evidence is kept per platform hash (spec p9/14 C18): reports/p5-gate.json, and
reports/p5-gate-<the first 12 hex of its phase-5 platform hash>.json for a later platform's pass. A
Phase 6 group's exit and Phase 9's exit each find the committed passing report of their own
platform hash.

Inputs: `inventory/features.yaml` (the Phase 1 rows: `target.phase: 1`),
`reports/p1-acceptance-tests.json` and `reports/p1-acceptance-meta.json` (which test covers which
row: `extract_acceptance.py`'s output at the kn-acceptance commit the Phase 1 gate ran, frozen as
history when the suites moved to kn-dev's `acceptance/`, spec ops/acceptance-in-kn-dev D7),
`reports/p1-gate.json` (`verdict.mjs merge` of the gate runs) and the §3 tables of `specs/p1/*.md`.

Sections: 1. the run (distribution, commits, workflow runs, dates, the run verdicts, every image
digest); 2. the cases per suite, topology and run, and the exclusions; 3. the Phase 1 rows, one
state per topology; 4. the deliberate changes a client sees (§3 rows whose "Visible…" cell starts
with "yes").

A gate case maps to a row when an `## Inventory rows` entry of its suite README names the row and
the case's file (every case of it) or its file and title path (that title path and below). A row is

- green: at least one gate case maps to it, and every mapped gate case passed in each run;
- red: a mapped gate case did not pass in a run (or is missing from one);
- untestable: no gate case maps to it, and a notes line `untestable: <why>` says why;
- untested: no gate case maps to it, and it has no `untestable:` note.

Notes lines `deferred: <what> — <Phase n | slice pn/m> (<spec ref>)` are listed under their row
(`check.py` checks their form). `--exit` fails when the gate did not pass, when the acceptance
mapping is not from the commit whose tests the gate ran (`commits.knAcceptance` when the result has
one, else `commits.knDev`), or when a Phase 1 row is red or untested.

Python 3.12 + PyYAML. Exit status: 0 done, 1 `--check` or `--exit` failed, 2 bad input.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

import yaml

from official_execution import canonical, verify as verify_execution
from feature_rows import load as load_feature_rows
from split_fixture_evidence import verify_report as verify_split_fixture_report

ROOT = Path(__file__).resolve().parents[2]
PHASE = 1
OUT = Path("reports/p1-parity.md")
GATE = Path("reports/p1-gate.json")
FEATURES = Path("inventory/features.yaml")
ACCEPTANCE = Path("reports/p1-acceptance-tests.json")
ACCEPTANCE_META = Path("reports/p1-acceptance-meta.json")
SPECS = Path("specs/p1")

SEP = " › "
ID_PREFIX = "kn-acc:"
STATES = ["green", "red", "untested", "untestable"]
DEFERRED_RE = re.compile(r"^deferred:\s*(?P<what>.+?)\s+—\s+(?P<when>Phase \d+|slice p\d+/\w+)\s+\((?P<ref>[^()]+)\)\s*$")
# The template's "## 3. Deliberate changes" (a spec may number it otherwise); a slice's annexes
# (contracts, reviews) have none, so their own "## 3." sections are not read.
SECTION3_RE = re.compile(r"^##\s+\d+\.\s+Deliberate changes\b")
HEADING_RE = re.compile(r"^#{1,2}\s")


class InputError(Exception):
    """A missing or malformed input: exit 2."""


# --- inputs


def read_json(path: Path, what: str):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        raise InputError(f"cannot read {what} {path}: {error.strerror}") from error
    except json.JSONDecodeError as error:
        raise InputError(f"{what} {path} is not JSON: {error}") from error


def notes_lines(notes) -> list[str]:
    return [line.strip() for line in str(notes or "").splitlines() if line.strip()]


@dataclass
class Row:
    id: str
    name: str
    decision: str
    untestable: str | None = None
    deferred: list[str] = field(default_factory=list)


def phase_rows(features_path: Path, phase: int = PHASE, first: int = 1) -> list[Row]:
    """The rows with `first <= target.phase <= phase`."""
    try:
        raw = load_feature_rows(features_path)
    except OSError as error:
        raise InputError(f"cannot read {features_path}: {error.strerror}") from error
    if not isinstance(raw, list):
        raise InputError(f"{features_path} is not a list of rows")
    rows = []
    for item in raw:
        target = (item.get("target") or {}).get("phase") if isinstance(item, dict) else None
        if type(target) is not int or not first <= target <= phase:
            continue
        row = Row(id=str(item["id"]), name=str(item.get("name") or ""), decision=str(item.get("decision") or ""))
        for line in notes_lines(item.get("notes")):
            low = line.lower()
            if low.startswith("untestable:"):
                row.untestable = line.split(":", 1)[1].strip()
            elif low.startswith("deferred:"):
                m = DEFERRED_RE.match(line)
                if not m:
                    raise InputError(f"row {row.id}: `{line}` is not `deferred: <what> — <Phase n | slice pn/m> (<spec ref>)`")
                row.deferred.append(f"{m['what']} — {m['when']} ({m['ref']})")
        rows.append(row)
    if not rows:
        raise InputError(f"{features_path} has no row through Phase {phase}" if first == 1
                         else f"{features_path} has no row of Phase {phase}")
    return rows


@dataclass(frozen=True)
class Mapping:
    file: str
    titles: tuple[str, ...]
    rows: tuple[str, ...]

    def covers(self, case: dict) -> bool:
        if case.get("file") != self.file:
            return False
        return tuple(str(case.get("title") or "").split(SEP)[: len(self.titles)]) == self.titles


def mappings(acceptance_path: Path, prefixes: tuple[str, ...] = (ID_PREFIX, "kn-dev:")) -> list[Mapping]:
    items = read_json(acceptance_path, "the acceptance mapping")
    return mapping_items(items, prefixes, acceptance_path)


def mapping_items(items: list, prefixes: tuple[str, ...], acceptance_path: Path | str) -> list[Mapping]:
    if not isinstance(items, list):
        raise InputError(f"{acceptance_path} is not a list of tests")
    out = []
    for item in items:
        test_id = str(item.get("id") or "")
        prefix = next((prefix for prefix in prefixes if test_id.startswith(prefix)), None)
        if prefix is None:
            raise InputError(f"{acceptance_path}: test id `{test_id}` does not start with an accepted prefix {prefixes}")
        file, *titles = test_id[len(prefix):].split(SEP)
        out.append(Mapping(file=file, titles=tuple(titles), rows=tuple(item.get("rows") or [])))
    return out


@dataclass(frozen=True)
class Change:
    number: str
    change: str
    visible: str
    why: str


def split_cells(line: str) -> list[str]:
    """A Markdown table line's cells: `|` inside a code span or escaped as `\\|` does not split."""
    cells, cell, code, i = [], [], False, 0
    text = line.strip()
    text = text[1:] if text.startswith("|") else text
    while i < len(text):
        ch = text[i]
        if ch == "\\" and i + 1 < len(text) and text[i + 1] == "|":
            cell.append("\\|")
            i += 2
            continue
        if ch == "`":
            code = not code
        if ch == "|" and not code:
            cells.append("".join(cell).strip())
            cell = []
        else:
            cell.append(ch)
        i += 1
    if "".join(cell).strip():
        cells.append("".join(cell).strip())
    return cells


def visible_changes(spec: Path) -> list[Change]:
    """§3 rows of one spec whose "Visible…" cell starts with "yes"."""
    lines = spec.read_text(encoding="utf-8").split("\n")
    start = next((i for i, line in enumerate(lines) if SECTION3_RE.match(line)), None)
    if start is None:
        return []
    header = None
    out = []
    for number, line in enumerate(lines[start + 1:], start=start + 2):
        if HEADING_RE.match(line):
            break
        if not line.startswith("|"):
            if header is not None:
                break
            continue
        cells = split_cells(line)
        if header is None:
            header = [c.lower() for c in cells]
            try:
                visible = next(i for i, c in enumerate(header) if c.startswith("visible"))
            except StopIteration as error:
                raise InputError(f"{spec}:{number}: the §3 table has no \"Visible…\" column") from error
            continue
        if all(set(c) <= set("-: ") for c in cells):
            continue
        if len(cells) != len(header):
            raise InputError(f"{spec}:{number}: a §3 row has {len(cells)} cells, the header {len(header)}")
        if cells[visible].strip("* ").lower().startswith("yes"):
            out.append(Change(number=cells[0], change=cells[1], visible=cells[visible], why=cells[-1]))
    return out


def spec_title(spec: Path) -> str:
    first = spec.read_text(encoding="utf-8").split("\n", 1)[0]
    return first.lstrip("# ").strip()


# --- the gate


def run_key(topology: str, ref: dict) -> tuple[str, str, int, int]:
    return (topology, str(ref["runId"]), int(ref["attempt"]), int(ref["run"]))



def gate_runs(gate: dict, group: str | None = None, root: Path = ROOT) -> dict[str, list[dict]]:
    """Each topology's run verdicts the gate result rests on, by run number.

    With `group` (a Phase 6 group report, spec p6/11 C3), a run counts as passed when that group
    passed in it and every execution check held, and the pair binds by the group's hash, not the
    list's."""
    if group is None:
        def passed(run: dict) -> bool:
            return bool(run.get("passed"))
    else:
        def passed(run: dict) -> bool:
            checks = ((run.get("execution") or {}).get("receipt") or {}).get("checks") or {"sealed": False}
            return ((run.get("groups") or {}).get(group) or {}).get("passed") is True and all(checks.values())
    if gate.get("kind") != "gate":
        raise InputError("the gate result's kind is not `gate`")
    split_reuse = None
    if "splitFixtureReuse" in gate:
        if group is not None:
            raise InputError("split fixture evidence cannot bind a grouped gate")
        try:
            split_reuse = verify_split_fixture_report(root, gate)
        except ValueError as error:
            raise InputError(str(error)) from error
    index = {}
    for run in gate.get("runs") or []:
        try:
            verify_execution(run)
        except ValueError as error:
            raise InputError(str(error)) from error
        workflow = run.get("workflow") or {}
        index[(run["topology"], str(workflow.get("runId")), int(workflow.get("attempt", 0)), int(run["run"]))] = run
    if group is None:
        def bound(run: dict):
            return run.get("list", {}).get("sha256")
    else:
        def bound(run: dict):
            return ((run.get("groups") or {}).get(group) or {}).get("hash")
    out = {}
    for topology, result in sorted((gate.get("topologies") or {}).items()):
        runs = []
        for ref in result.get("runs") or []:
            key = run_key(topology, ref)
            if key not in index:
                raise InputError(f"the gate result names run {key} of {topology}, but has no verdict for it")
            runs.append(index[key])
        out[topology] = sorted(runs, key=lambda r: (r["run"], r["workflow"]["runId"], r["workflow"]["attempt"]))
        expected_commits = gate.get("commits")
        if split_reuse and topology == "all-in-one":
            expected_commits = {"knDev": split_reuse["baseCommit"]}
        if gate.get("phase", 1) >= 2 and result.get("passed"):
            if (len(runs) != 2 or {r["run"] for r in runs} != {1, 2}
                    or not all(passed(r) for r in runs)
                    or any(ref.get("passed") != passed(r) for ref, r in zip(result["runs"], runs))
                    or any(r.get("phase") != gate["phase"] for r in runs)
                    or any(r.get("distribution") != gate.get("distribution") or r.get("commits") != expected_commits for r in runs)
                    or runs[0].get("workflow") != runs[1].get("workflow")
                    or runs[0].get("list") != runs[1].get("list")):
                raise InputError(f"passing Phase {gate['phase']} topology lacks two matching sealed passing runs")
    if gate.get("phase", 1) >= 2 and gate.get("passed"):
        if (set(out) != {"all-in-one", "split"}
                or not all(result.get("passed") for result in gate["topologies"].values())
                or len({bound(r) for selected in out.values() for r in selected}) != 1):
            raise InputError(f"passing Phase {gate['phase']} gate lacks both passing topologies")
    if not out:
        raise InputError("the gate result has no topology")
    return out


@dataclass
class RowState:
    state: str
    gate_cases: int = 0
    not_passed: list[str] = field(default_factory=list)


def row_states(rows: list[Row], maps: list[Mapping], runs_by_topology: dict[str, list[dict]]) -> dict[str, dict[str, RowState]]:
    by_row: dict[str, list[Mapping]] = {}
    for m in maps:
        for rid in m.rows:
            by_row.setdefault(rid, []).append(m)
    out: dict[str, dict[str, RowState]] = {}
    for row in rows:
        out[row.id] = {}
        mine = by_row.get(row.id, [])
        for topology, runs in runs_by_topology.items():
            # Every mapped gate case of each run, by case id.
            per_run = [{c["id"]: c for c in run.get("cases") or [] if c.get("gate") and any(m.covers(c) for m in mine)}
                       for run in runs]
            ids = sorted(set().union(*per_run)) if per_run else []
            if not ids:
                out[row.id][topology] = RowState("untestable" if row.untestable else "untested")
                continue
            failing = []
            for case_id in ids:
                outcomes = [cases[case_id]["outcome"] if case_id in cases else "missing" for cases in per_run]
                if any(o != "passed" for o in outcomes):
                    failing.append(f"{case_id} ({', '.join(f'run {r['run']}: {o}' for r, o in zip(runs, outcomes))})")
            out[row.id][topology] = RowState("red" if failing else "green", gate_cases=len(ids), not_passed=failing)
    return out


# --- the report


def cell(text: str) -> str:
    return str(text).replace("|", "\\|").replace("\n", " ")


def short(sha: str | None, n: int = 12) -> str:
    return (sha or "?")[:n]


def add_images(add, all_runs: list[dict], level: str) -> None:
    add(f"{level} Images")
    add("")
    images: dict[tuple[str, str, str], list[str]] = {}
    for run in all_runs:
        for image in run.get("images") or []:
            key = (image["service"], image["image"].split("@", 1)[0], image["digest"])
            images.setdefault(key, []).append(f"{run['topology']} {run['run']}")
    add("| Service | Image | Digest | Runs |")
    add("|---|---|---|---|")
    for (service, image, digest), where in sorted(images.items()):
        add(f"| {service} | `{image}` | `{digest}` | {', '.join(sorted(set(where)))} |")
    add("")


def add_cases(add, all_runs: list[dict], level: str, suite_ids: list[str] | None = None,
              exclusion_cases: set[str] | None = None) -> None:
    """The cases per suite and run, then the exclusions; only `suite_ids` and `exclusion_cases` when given."""
    columns = [(run["topology"], run["run"]) for run in all_runs]
    suites: dict[str, str] = {}
    for run in all_runs:
        for suite in run.get("suites") or []:
            if suite_ids is None or suite["id"] in suite_ids:
                suites.setdefault(suite["id"], suite["dir"])
    add("| Suite | Directory | " + " | ".join(f"{t} {n}" for t, n in columns) + " |")
    add("|---|---|" + "---:|" * len(columns))
    for suite_id, directory in suites.items():
        cells = []
        for run in all_runs:
            found = next((s for s in run.get("suites") or [] if s["id"] == suite_id), None)
            cells.append(f"{found['passed']} of {found['gate']}" if found else "—")
        add(f"| {suite_id} | `{directory}` | " + " | ".join(cells) + " |")
    add("")
    add(f"{level} Exclusions")
    add("")
    exclusions: dict[str, dict] = {}
    for run in all_runs:
        for use in run.get("exclusions") or []:
            if exclusion_cases is not None and use["case"] not in exclusion_cases:
                continue
            entry = exclusions.setdefault(use["case"], {"use": use, "matched": {}})
            entry["matched"][f"{run['topology']} {run['run']}"] = use.get("matched", 0)
    if exclusions:
        add("| Case | Why | Topologies | Status | Cases matched |")
        add("|---|---|---|---|---|")
        for case, entry in exclusions.items():
            use = entry["use"]
            matched = ", ".join(f"{k}: {v}" for k, v in entry["matched"].items())
            add(f"| `{cell(case)}` | {cell(use.get('why', ''))} | {', '.join(use.get('topologies') or ['all'])} | "
                f"{use.get('status', '?')} | {matched} |")
    else:
        add("None.")
    add("")


def render(rows: list[Row], maps: list[Mapping], mapping_ref: str | None, gate: dict,
           specs: list[tuple[str, str, list[Change]]], phase: int = PHASE, cumulative: bool = True,
           root: Path = ROOT) -> str:
    runs_by_topology = gate_runs(gate, root=root)
    topologies = list(runs_by_topology)
    states = row_states(rows, maps, runs_by_topology)
    all_runs = [run for runs in runs_by_topology.values() for run in runs]
    gate_commits = gate.get("commits") or (all_runs[0]["commits"] if all_runs else {})
    lines: list[str] = []
    add = lines.append

    add(f"# Phase {phase} parity report")
    add("")
    mapping_repo = "kn-acceptance" if gate_commits.get("knAcceptance") else "kn-dev"
    spec_paths = "`specs/p1/`" if phase == 1 else f"`specs/p1/` through `specs/p{phase}/`"
    if cumulative:
        add("Generated by `inventory/gen/parity.py` from `inventory/features.yaml`, "
            f"`reports/p{phase}-acceptance-tests.json` ({mapping_repo} `{short(mapping_ref)}`), `reports/p{phase}-gate.json` "
            f"and the §3 tables of {spec_paths}. Do not edit it: CI regenerates it and fails on a difference (spec p1/12).")
    else:
        add("Generated by `inventory/gen/parity.py` from `inventory/features.yaml`, "
            f"`reports/p{phase}-acceptance-tests.json` ({mapping_repo} `{short(mapping_ref)}`), `reports/p{phase}-gate.json`, "
            f"`acceptance/gate/p{phase}.yaml` at the gate's tests commit and the §3 tables of `specs/p{phase}/`. "
            "Do not edit it: CI regenerates it and fails on a difference (spec p9/14 R10).")
        add("")
        add(f"Phase {phase}'s gate is not cumulative: it covers the `target.phase: {phase}` rows only. The rows through "
            f"Phase {LINKED_PHASE} are in [`reports/p{LINKED_PHASE}-parity.md`](p{LINKED_PHASE}-parity.md).")
    add("")
    add(f"**Gate: {'passed' if gate.get('passed') else 'not passed'}.**")
    for reason in gate.get("reasons") or []:
        add(f"- {reason}")
    if mapping_ref != tests_commit(gate_commits):
        add(f"- The row mapping is from `{short(mapping_ref)}`, the gate ran the tests of "
            f"`{short(tests_commit(gate_commits))}`: rerun `extract_acceptance.py` at the gate's commit.")
    add("")
    add("| State | " + " | ".join(topologies) + " |")
    add("|---|" + "---:|" * len(topologies))
    for state in STATES:
        add(f"| {state} | " + " | ".join(str(sum(1 for r in rows if states[r.id][t].state == state)) for t in topologies) + " |")
    add("")

    # 1. The run
    dist = gate.get("distribution") or (all_runs[0]["distribution"] if all_runs else {})
    add("## 1. The run")
    add("")
    add(f"- Distribution: `{dist.get('name', '?')}`, `distribution.yaml` sha256 `{dist.get('sha256', '?')}`")
    add(f"- Commits: kn-dev `{gate_commits.get('knDev', '?')}`"
        + (f", kn-acceptance `{gate_commits['knAcceptance']}`" if "knAcceptance" in gate_commits else ""))
    if proof := gate.get("splitFixtureReuse"):
        add(f"- All-in-one evidence retained from `{proof['baseCommit']}` under the Phase 5 split-only fixture binding.")
        add(f"- Checked fixture changes: {', '.join(f'`{path}`' for path in proof['paths'])}")
    add(f"- Merged: {gate.get('generatedAt', '?')}")
    add("")
    add("| Topology | Run | Workflow run | Started | Finished | Verdict | Gate cases passed |")
    add("|---|---:|---|---|---|---|---:|")
    for run in all_runs:
        wf = run["workflow"]
        ref = f"[{wf['runId']}/{wf['attempt']}]({wf['url']})" if wf.get("url") else f"{wf['runId']}/{wf['attempt']}"
        counts = run.get("counts") or {}
        add(f"| {run['topology']} | {run['run']} | {ref} | {run.get('startedAt', '?')} | {run.get('finishedAt', '?')} | "
            f"{'passed' if run.get('passed') else 'failed'} | {counts.get('passed', 0)} of {counts.get('gate', 0)} |")
    add("")
    add_images(add, all_runs, "###")

    # 2. The cases
    add("## 2. The cases")
    add("")
    add("Gate cases passed of gate cases, per suite, topology and run.")
    add("")
    add_cases(add, all_runs, "###")

    # 3. The Phase 1 rows
    add("## 3. The Phase 1 rows" if phase == 1 else f"## 3. The rows through Phase {phase}" if cumulative
        else f"## 3. The Phase {phase} rows")
    add("")
    add("A row is green when gate cases map to it and every one passed in each run, red when one did not, "
        "untestable when none maps to it and an `untestable:` note says why, untested otherwise. "
        "The count is the mapped gate cases.")
    add("")
    add("| Row | Name | Decision | " + " | ".join(topologies) + " |")
    add("|---|---|---|" + "---|" * len(topologies))
    for row in rows:
        cells = []
        for t in topologies:
            s = states[row.id][t]
            cells.append(f"{s.state} ({s.gate_cases})" if s.gate_cases else s.state)
        add(f"| `{row.id}` | {cell(row.name)} | {row.decision} | " + " | ".join(cells) + " |")
    add("")
    red = [(row, t, states[row.id][t]) for row in rows for t in topologies if states[row.id][t].state == "red"]
    if red:
        add("### Red rows")
        add("")
        for row, t, s in red:
            add(f"- `{row.id}` on {t}:")
            for case in s.not_passed:
                add(f"  - {case}")
        add("")
    untestable = [row for row in rows if any(states[row.id][t].state == "untestable" for t in topologies)]
    if untestable:
        add("### Untestable rows")
        add("")
        for row in untestable:
            add(f"- `{row.id}`: {row.untestable}")
        add("")
    deferred = [row for row in rows if row.deferred]
    add("### Deferred parts")
    add("")
    if deferred:
        for row in deferred:
            add(f"- `{row.id}`:")
            for line in row.deferred:
                add(f"  - {line}")
    else:
        add("None.")
    add("")

    # 4. Deliberate changes a client sees
    add("## 4. Deliberate changes a client sees")
    add("")
    scope = ("a Phase 1 spec" if phase == 1 else f"a spec from Phase 1 through Phase {phase}" if cumulative
             else f"a Phase {phase} spec")
    add(f"Every §3 row of {scope} whose \"Visible to a client?\" cell starts with \"yes\".")
    add("")
    for path, title, changes in specs:
        if not changes:
            continue
        add(f"### {title} (`{path}`)")
        add("")
        add("| # | Change | Visible to a client? | Why |")
        add("|---|---|---|---|")
        for c in changes:
            add(f"| {c.number} | {c.change} | {c.visible} | {c.why} |")
        add("")
    return "\n".join(lines).rstrip("\n") + "\n"


def tests_commit(commits: dict) -> str | None:
    """The commit whose tests the gate ran: kn-acceptance's in the Phase 1 record, else kn-dev's."""
    return commits.get("knAcceptance") or commits.get("knDev")


def exit_problems(rows: list[Row], maps: list[Mapping], mapping_ref: str | None, gate: dict, root: Path = ROOT) -> list[str]:
    """Why Phase 1's Exit does not hold (spec p1/12 → Exit 1 and 2, R27); empty when it does."""
    problems = []
    if not gate.get("passed"):
        problems.append("the gate did not pass")
    runs_by_topology = gate_runs(gate, root=root)
    commits = gate.get("commits") or {}
    if mapping_ref != tests_commit(commits):
        problems.append(f"the row mapping is from {short(mapping_ref)}, the gate ran the tests of {short(tests_commit(commits))}")
    states = row_states(rows, maps, runs_by_topology)
    for row in rows:
        for topology, s in states[row.id].items():
            if s.state in ("red", "untested"):
                problems.append(f"{row.id} is {s.state} on {topology}")
    return problems


# --- Phase 6: gate groups (spec p6/11 C3, C13, C14, Q1)


GROUPED_PHASE = 6
ROW_ID_RE = re.compile(r"`([a-z0-9-]+(?:\.[a-z0-9-]+)+)`")


def read_list(path: Path) -> dict:
    """A grouped gate list: `groups:`, and every suite entry in one of them."""
    try:
        data = yaml.safe_load(path.read_text(encoding="utf-8"))
    except OSError as error:
        raise InputError(f"cannot read the gate list {path}: {error.strerror}") from error
    except yaml.YAMLError as error:
        raise InputError(f"the gate list {path} is not YAML: {error}") from error
    if not isinstance(data, dict) or not isinstance(data.get("groups"), dict) or not data["groups"]:
        raise InputError(f"{path} has no `groups:` (spec p6/11 C2)")
    for entry in data.get("suites") or []:
        if entry.get("group") not in data["groups"]:
            raise InputError(f"{path}: suite {entry.get('id')} names no group of the list")
    return data


def entry_prefixes(entry: dict) -> list[str]:
    """An entry's case-id prefixes: `<dir>/<testDir>/` (`<dir>/` for testDir "."), or `<dir>/<script> › ` per probe."""
    if "probes" in entry:
        return [f"{entry['dir']}/{script}{SEP}" for script in entry["probes"]]
    test_dir = entry.get("testDir", "tests")
    return [f"{entry['dir']}/" if test_dir == "." else f"{entry['dir']}/{test_dir}/"]


def pertains(exclusion: dict, prefixes: list[str]) -> bool:
    literal = str(exclusion["case"]).split("*", 1)[0]
    return any(literal.startswith(p) or p.startswith(literal) for p in prefixes)


def group_entries(gate_list: dict, name: str) -> list[dict]:
    return [entry for entry in gate_list.get("suites") or [] if entry.get("group") == name]


def group_exclusions(gate_list: dict, name: str) -> list[dict]:
    prefixes = [p for entry in group_entries(gate_list, name) for p in entry_prefixes(entry)]
    return [e for e in gate_list.get("exclude") or [] if pertains(e, prefixes)]


def group_hash(gate_list: dict, name: str) -> str:
    """The group hash (spec p6/11 Terms, C3), as `acceptance/gate/lib/list.mjs` `groupHash` computes it."""
    definition = {
        "phase": gate_list.get("phase"),
        "group": {"name": name, **gate_list["groups"][name]},
        "suites": [{k: v for k, v in entry.items() if k != "timeout"} for entry in group_entries(gate_list, name)],
        "exclude": group_exclusions(gate_list, name),
    }
    if "env" in gate_list:  # JSON.stringify drops an absent (undefined) key
        definition["env"] = gate_list["env"]
    try:
        return hashlib.sha256(canonical(definition)).hexdigest()
    except ValueError as error:
        raise InputError(f"group {name}: {error}") from error


@dataclass
class Group:
    name: str
    slices: list[str]
    needs: list[str]
    hash: str
    suites: list[str]
    exclusions: set[str]
    report: dict | None = None
    runs: dict[str, list[dict]] = field(default_factory=dict)

    @property
    def exited(self) -> bool:
        return bool(self.report and self.report.get("passed"))


def read_groups(root: Path, phase: int, gate_list: dict) -> dict[str, Group]:
    """Every group of the list, with its committed report (checked against its current hash) or none."""
    groups = {}
    for name, item in gate_list["groups"].items():
        groups[name] = Group(name=name, slices=list(item.get("slices") or []), needs=list(item.get("needs") or []),
                             hash=group_hash(gate_list, name),
                             suites=[str(entry["id"]) for entry in group_entries(gate_list, name)],
                             exclusions={str(e["case"]) for e in group_exclusions(gate_list, name)})
    for path in sorted((root / "reports").glob(f"p{phase}-*-gate.json")):
        name = path.name[len(f"p{phase}-"):-len("-gate.json")]
        rel = path.relative_to(root).as_posix()
        if name not in groups:
            raise InputError(f"{rel}: the list has no group {name}")
        group = groups[name]
        report = read_json(path, "the group report")
        if report.get("phase") != phase or any(run.get("phase") != phase for run in report.get("runs") or []):
            raise InputError(f"{rel}: gate and run phases must match requested Phase {phase}")
        if any("knAcceptance" in (result.get("commits") or {}) for result in [report, *(report.get("runs") or [])]):
            raise InputError(f"{rel}: later-phase acceptance must come from its exact kn-dev tests commit")
        meta = report.get("group") or {}
        if meta.get("name") != name:
            raise InputError(f"{rel}: its group is {meta.get('name')!r}, not {name}")
        if (meta.get("hash") != group.hash or list(meta.get("slices") or []) != group.slices
                or list(meta.get("suites") or []) != group.suites or set(meta.get("needs") or {}) != set(group.needs)):
            raise InputError(f"{rel}: group {name}'s report is stale: it is of hash {short(meta.get('hash'))}, "
                             f"the list's group {name} is now {short(group.hash)}; run the group's gate again")
        for run in report.get("runs") or []:
            if ((run.get("groups") or {}).get(name) or {}).get("hash") != group.hash:
                raise InputError(f"{rel}: run {run.get('topology')} {run.get('run')} did not run group {name} at its hash")
        try:
            group.runs = gate_runs(report, group=name, root=root)
        except InputError as error:
            raise InputError(f"{rel}: {error}") from error
        group.report = report
    return groups


def slice_rows(root: Path, phase: int) -> dict[str, set[str]]:
    """Slice id -> row ids, as `check.py` reads them: the phase README's slice table and each spec's `Inventory rows:`."""
    out: dict[str, set[str]] = {}
    readme = root / f"specs/p{phase}/README.md"
    if readme.exists():
        column = None
        for line in readme.read_text(encoding="utf-8").splitlines():
            if not line.startswith("|"):
                column = None
                continue
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if column is None:
                column = cells.index("Inventory rows") if "Inventory rows" in cells else -1
                continue
            if column < 0 or all(set(c) <= set("-: ") for c in cells) or len(cells) <= column:
                continue
            out.setdefault(f"p{phase}/{cells[0]}", set()).update(ROW_ID_RE.findall(cells[column]))
    for spec in sorted((root / f"specs/p{phase}").glob("[0-9]*.md")):
        sid = f"p{phase}/{spec.name.split('-', 1)[0]}"
        for line in spec.read_text(encoding="utf-8").splitlines():
            if line.startswith("Inventory rows:"):
                out.setdefault(sid, set()).update(ROW_ID_RE.findall(line))
    return out


@dataclass
class GroupedState:
    state: str
    groups: list[str]
    gate_cases: int = 0
    not_passed: list[str] = field(default_factory=list)
    pending: list[str] = field(default_factory=list)


def grouped_states(rows: list[Row], maps: list[Mapping], groups: dict[str, Group], topologies: list[str],
                   slices: dict[str, set[str]],
                   inherited: dict[str, dict[str, GroupedState]] | None = None) -> dict[str, dict[str, GroupedState]]:
    """A row's state per topology: that of the groups whose entries run its mapped tests (spec p6/11 C13).

    A group with a report runs a row's tests when one of its gate cases (`case.suite` in the
    group's entries) maps to the row; a group without one, when one of its slices names the row.
    A row is red when one of its groups is red, else pending while one has not exited, else green."""
    per_group: dict[str, dict[str, dict[str, RowState]]] = {}
    for group in groups.values():
        if group.report is None:
            continue
        runs = {t: [{**run, "cases": [c for c in run.get("cases") or [] if c.get("suite") in group.suites]}
                    for run in group.runs.get(t, [])] for t in topologies}
        per_group[group.name] = row_states(rows, maps, runs)
    out: dict[str, dict[str, GroupedState]] = {}
    for row in rows:
        mine = []
        for group in groups.values():
            if group.name in per_group:
                if any(s.gate_cases for s in per_group[group.name][row.id].values()):
                    mine.append(group.name)
            elif any(row.id in slices.get(sid, ()) for sid in group.slices):
                mine.append(group.name)
        out[row.id] = {}
        for t in topologies:
            if not mine:
                available = (inherited or {}).get(row.id)
                out[row.id][t] = available[t] if available else GroupedState("untestable" if row.untestable else "untested", [])
                continue
            pending = [g for g in mine if not groups[g].exited]
            ran = [per_group[g][row.id][t] for g in mine if g not in pending]
            failing = [case for s in ran for case in s.not_passed]
            cases = sum(s.gate_cases for s in ran)
            if failing or any(s.state != "green" for s in ran):
                state = "red"
            else:
                state = "pending" if pending else "green"
            out[row.id][t] = GroupedState(state, mine, gate_cases=cases, not_passed=failing, pending=pending)
    return out


def grouped_input(root: Path, phase: int) -> tuple[list[Row], list[Mapping], str | None, dict, dict[str, Group], dict[str, set[str]]]:
    rows = phase_rows(root / FEATURES, phase, first=phase)
    gate_list = read_list(root / f"acceptance/gate/p{phase}.yaml")
    groups = read_groups(root, phase, gate_list)
    acceptance_path = Path(f"reports/p{phase}-acceptance-tests.json")
    meta_path = Path(f"reports/p{phase}-acceptance-meta.json")
    if any(g.report for g in groups.values()) or (root / acceptance_path).exists() or (root / meta_path).exists():
        maps = mappings(root / acceptance_path, ("kn-dev:",))
        mapping_ref = read_json(root / meta_path, "the acceptance mapping's meta").get("refSha")
    else:  # frozen at the first exit (C14): until then every row waits
        maps, mapping_ref = [], None
    return rows, maps, mapping_ref, gate_list, groups, slice_rows(root, phase)


def newest_report(groups: dict[str, Group]) -> dict | None:
    reports = [g.report for g in groups.values() if g.report]
    return max(reports, key=lambda r: str(r.get("generatedAt") or "")) if reports else None


def render_grouped(rows: list[Row], maps: list[Mapping], mapping_ref: str | None, gate_list: dict,
                   groups: dict[str, Group], slices: dict[str, set[str]], specs: list[tuple[str, str, list[Change]]],
                   phase: int, coverage: Phase5Coverage | None = None) -> str:
    topologies = list(gate_list.get("topologies") or ["all-in-one", "split"])
    states = grouped_states(rows, maps, groups, topologies, slices, coverage.states if coverage else None)
    lines: list[str] = []
    add = lines.append

    add(f"# Phase {phase} parity report")
    add("")
    mapping = (f"`reports/p{phase}-acceptance-tests.json` (kn-dev `{short(mapping_ref)}`)" if mapping_ref
               else f"`reports/p{phase}-acceptance-tests.json` (not frozen yet: no group has exited)")
    add("Generated by `inventory/gen/parity.py` from `inventory/features.yaml`, "
        f"{mapping}, `acceptance/gate/p{phase}.yaml`, every `reports/p{phase}-<group>-gate.json` "
        f"and the §3 tables of `specs/p{phase}/`. Do not edit it: CI regenerates it and fails on a difference (spec p6/11 C13).")
    add("")
    add(f"Phase {phase}'s gate is not cumulative: it covers the `target.phase: {phase}` rows only. The rows through "
        f"Phase {phase - 1} are in [`reports/p{phase - 1}-parity.md`](p{phase - 1}-parity.md).")
    add("")
    exited = [g for g in groups.values() if g.exited]
    add(f"**Groups exited: {len(exited)} of {len(groups)}.**")
    newest = newest_report(groups)
    if newest and mapping_ref != tests_commit(newest.get("commits") or {}):
        add(f"- The row mapping is from `{short(mapping_ref)}`, the newest group report ran the tests of "
            f"`{short(tests_commit(newest.get('commits') or {}))}`: rerun `extract_acceptance.py` at its commit.")
    if coverage:
        if coverage.path:
            add(f"- Earlier-phase row evidence: [`{coverage.path}`]({Path(coverage.path).name}), exact kn-dev tests commit `{coverage.commit}`. Its Phase 5 platform hash matches the newest group report.")
        else:
            add("- Earlier-phase row evidence: pending a matching passing Phase 5 report and a Phase 6 group report.")
    add("")
    add("| State | " + " | ".join(topologies) + " |")
    add("|---|" + "---:|" * len(topologies))
    for state in [*STATES, "pending"]:
        add(f"| {state} | " + " | ".join(str(sum(1 for r in rows if states[r.id][t].state == state)) for t in topologies) + " |")
    add("")

    # 1. The groups
    add("## 1. The groups")
    add("")
    add("A group exits when its report passed: two consecutive passing runs on each topology, bound by its hash (spec p6/11 C3).")
    add("")
    add("| Group | Slices | Needs | Hash | Report | " + " | ".join(topologies) + " |")
    add("|---|---|---|---|---|" + "---|" * len(topologies))
    for g in groups.values():
        if g.report is None:
            report, cells = "none", ["pending"] * len(topologies)
        else:
            report = f"`reports/p{phase}-{g.name}-gate.json`, {'passed' if g.exited else 'not passed'}"
            cells = ["passed" if (g.report.get("topologies") or {}).get(t, {}).get("passed") else "not passed" for t in topologies]
        add(f"| `{g.name}` | {', '.join(g.slices)} | {', '.join(f'`{n}`' for n in g.needs) or '—'} | `{short(g.hash)}` | "
            f"{report} | " + " | ".join(cells) + " |")
    add("")
    for reason in [f"`{g.name}`: {reason}" for g in groups.values() if g.report for reason in g.report.get("reasons") or []]:
        add(f"- {reason}")
    if any(g.report and g.report.get("reasons") for g in groups.values()):
        add("")

    # 2. The runs
    add("## 2. The runs")
    add("")
    if not any(g.report for g in groups.values()):
        add("None: no group report is committed yet.")
        add("")
    for g in groups.values():
        if g.report is None:
            continue
        report = g.report
        all_runs = [run for runs in g.runs.values() for run in runs]
        commits = report.get("commits") or {}
        dist = report.get("distribution") or {}
        add(f"### `{g.name}`")
        add("")
        add(f"- Distribution: `{dist.get('name', '?')}`, `distribution.yaml` sha256 `{dist.get('sha256', '?')}`")
        add(f"- Commits: kn-dev `{commits.get('knDev', '?')}`")
        add(f"- Merged: {report.get('generatedAt', '?')}")
        needs = (report.get("group") or {}).get("needs") or {}
        if needs:
            add("- Needs: " + ", ".join(f"`{n}` {'passed' if v.get('passed') else 'not passed'} at `{short(v.get('hash'))}`"
                                        for n, v in sorted(needs.items())))
        add("")
        add("| Topology | Run | Workflow run | Started | Finished | Run verdict | Group verdict | Group cases passed |")
        add("|---|---:|---|---|---|---|---|---:|")
        for run in all_runs:
            wf = run["workflow"]
            ref = f"[{wf['runId']}/{wf['attempt']}]({wf['url']})" if wf.get("url") else f"{wf['runId']}/{wf['attempt']}"
            verdict = (run.get("groups") or {}).get(g.name) or {}
            ok = int(verdict.get("cases", 0)) - int(verdict.get("failed", 0)) - int(verdict.get("skipped", 0))
            add(f"| {run['topology']} | {run['run']} | {ref} | {run.get('startedAt', '?')} | {run.get('finishedAt', '?')} | "
                f"{'passed' if run.get('passed') else 'failed'} | {'passed' if verdict.get('passed') else 'failed'} | "
                f"{ok} of {verdict.get('cases', 0)} |")
        add("")
        add_images(add, all_runs, "####")
        add("#### Cases")
        add("")
        add("Gate cases passed of gate cases, per entry of the group, topology and run.")
        add("")
        add_cases(add, all_runs, "####", suite_ids=g.suites, exclusion_cases=g.exclusions)

    # 3. The rows
    add(f"## 3. The Phase {phase} rows")
    add("")
    add("A row's groups are those whose entries run its mapped tests. It is green when every one of them exited and "
        "every mapped gate case passed in each run, red when one did not, pending while a group has not exited, "
        "untestable when no group runs it and an `untestable:` note says why, untested otherwise. "
        "The count is the mapped gate cases of the exited groups.")
    if coverage:
        add("Rows named in `specs/p6/phase5-coverage.json` with no Phase 6 group coverage use the matched Phase 5 pair; their required mapped cases must all pass on both topologies.")
    add("")
    add("| Row | Name | Decision | Groups | " + " | ".join(topologies) + " |")
    add("|---|---|---|---|" + "---|" * len(topologies))
    for row in rows:
        cells = []
        for t in topologies:
            s = states[row.id][t]
            if s.state == "pending":
                cells.append("pending (" + ", ".join(f"`{n}`" for n in s.pending) + ")")
            else:
                cells.append(f"{s.state} ({s.gate_cases})" if s.gate_cases else s.state)
        mine = next(iter(states[row.id].values())).groups
        add(f"| `{row.id}` | {cell(row.name)} | {row.decision} | {', '.join(f'`{n}`' for n in mine) or '—'} | "
            + " | ".join(cells) + " |")
    add("")
    red = [(row, t, states[row.id][t]) for row in rows for t in topologies if states[row.id][t].state == "red"]
    if red:
        add("### Red rows")
        add("")
        for row, t, s in red:
            add(f"- `{row.id}` on {t}:")
            for case in s.not_passed:
                add(f"  - {case}")
        add("")
    untestable = [row for row in rows if any(states[row.id][t].state == "untestable" for t in topologies)]
    if untestable:
        add("### Untestable rows")
        add("")
        for row in untestable:
            add(f"- `{row.id}`: {row.untestable}")
        add("")
    deferred = [row for row in rows if row.deferred]
    add("### Deferred parts")
    add("")
    if deferred:
        for row in deferred:
            add(f"- `{row.id}`:")
            for line in row.deferred:
                add(f"  - {line}")
    else:
        add("None.")
    add("")

    # 4. Deliberate changes a client sees
    add("## 4. Deliberate changes a client sees")
    add("")
    add(f"Every §3 row of a Phase {phase} spec whose \"Visible to a client?\" cell starts with \"yes\".")
    add("")
    for path, title, changes in specs:
        if not changes:
            continue
        add(f"### {title} (`{path}`)")
        add("")
        add("| # | Change | Visible to a client? | Why |")
        add("|---|---|---|---|")
        for c in changes:
            add(f"| {c.number} | {c.change} | {c.visible} | {c.why} |")
        add("")
    return "\n".join(lines).rstrip("\n") + "\n"


# Q1 (Craig, 2026-11-23): a group exits on a platform whose Phase 5 gate passed.

GIT_TIMEOUT = 60


def find_distribution(root: Path, sha256: str | None, commit: str | None = None) -> dict | None:
    """The distribution whose bytes hash to `sha256`, from the tree, tests commit or Git history."""
    if not sha256:
        return None
    current = root / "distribution.yaml"
    if current.is_file() and hashlib.sha256(current.read_bytes()).hexdigest() == sha256:
        return yaml.safe_load(current.read_bytes())
    if commit:
        # The acceptance commit can be retained by a tag outside main's ancestry after a squash merge.
        try:
            pinned = git_show(root, commit, "distribution.yaml")
        except InputError:
            pinned = None
        if pinned is not None and hashlib.sha256(pinned).hexdigest() == sha256:
            return yaml.safe_load(pinned)
    try:
        log = subprocess.run(["git", "-C", str(root), "log", "--format=%H", "--", "distribution.yaml"],
                             capture_output=True, check=True, timeout=GIT_TIMEOUT, text=True)
        for commit in log.stdout.split():
            shown = subprocess.run(["git", "-C", str(root), "show", f"{commit}:distribution.yaml"],
                                   capture_output=True, timeout=GIT_TIMEOUT)
            if shown.returncode == 0 and hashlib.sha256(shown.stdout).hexdigest() == sha256:
                return yaml.safe_load(shown.stdout)
    except (OSError, subprocess.SubprocessError):
        return None
    return None


def load_platform_hash(root: Path):
    """`platform_hash(data, root, phase)` and its error type from the checkout's `scripts/distribution.py`."""
    path = root / "scripts/distribution.py"
    if not path.is_file():
        raise InputError(f"cannot read {path}: platform_hash is needed for the Phase 5 check (spec p6/11 Q1)")
    name = "_parity_distribution"
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.path.insert(0, str(path.parent))  # its sibling imports (oci_verify)
    sys.modules[name] = module
    try:
        spec.loader.exec_module(module)
    finally:
        sys.path.remove(str(path.parent))
    return module.platform_hash, getattr(module, "Problem", ValueError)


P5_GATE = "reports/p5-gate.json"
P5_PER_HASH = re.compile(r"^p5-gate-([0-9a-f]{12})\.json$")


def phase5_reports(root: Path) -> list[Path]:
    """The committed Phase 5 gate results: reports/p5-gate.json, then each per-hash one (spec p9/14 C18)."""
    out = [root / P5_GATE] if (root / P5_GATE).is_file() else []
    for path in sorted((root / "reports").glob("p5-gate-*.json")):
        if not P5_PER_HASH.match(path.name):
            raise InputError(f"reports/{path.name}: a per-hash Phase 5 report is p5-gate-<12 hex>.json (spec p9/14 C18)")
        out.append(path)
    return out


def phase5_problems(root: Path, exits: list[tuple[str, dict]]) -> list[str]:
    """Why an exit lacks the Phase 5 pass on its platform (spec p6/11 Q1, p9/14 R4, C18); empty when it has it.

    `exits` are (label, gate result) pairs: a Phase 6 group's report, or the Phase 9 gate. Each needs a
    committed passing Phase 5 report of its own phase-5 platform hash, reports/p5-gate.json or
    reports/p5-gate-<hash>.json."""
    if not exits:
        return []
    paths = phase5_reports(root)
    if not paths:
        return [f"{label}: no committed {P5_GATE} (spec p6/11 Q1)" for label, _ in exits]
    platform_hash, problem = load_platform_hash(root)

    def hash_of(result: dict, what: str) -> tuple[str | None, str | None]:
        sha = (result.get("distribution") or {}).get("sha256")
        data = find_distribution(root, sha, tests_commit(result.get("commits") or {}))
        if data is None:
            return None, f"{what}'s distribution.yaml (sha256 {short(sha)}) is not in this checkout's history"
        try:
            return platform_hash(data, root, 5), None
        except problem as error:
            return None, f"{what}'s distribution.yaml: {error}"

    passing: dict[str, str] = {}
    failed: list[str] = []
    for path in paths:
        rel = path.relative_to(root).as_posix()
        gate = read_json(path, "the Phase 5 gate result")
        if gate.get("phase") != 5:
            raise InputError(f"{rel} is not a Phase 5 gate result")
        gate_runs(gate, root=root)
        if not gate.get("passed"):
            failed.append(rel)
            continue
        p5, why = hash_of(gate, f"the Phase 5 gate {rel}")
        if why:
            return [f"{label}: {why}" for label, _ in exits]
        named = P5_PER_HASH.match(path.name)
        if named and p5[:12] != named[1]:
            raise InputError(f"{rel}: its phase-5 platform hash is {short(p5)}, not the one its name gives (spec p9/14 C18)")
        passing.setdefault(p5, rel)
    if not passing:
        return [f"{label}: {', '.join(failed)} did not pass (spec p6/11 Q1)" for label, _ in exits]
    out = []
    for label, report in exits:
        mine, why = hash_of(report, label)
        if why:
            out.append(why)
        elif mine not in passing:
            out.append(f"{label}: its platform ({short(mine)}) is not the one Phase 5 passed on "
                       f"({', '.join(short(h) for h in passing)}): the same platform.commit and the digest of every "
                       "image the Phase 5 stack runs (spec p6/11 Q1)")
    return out


def group_exit_problems(root: Path, groups: dict[str, Group]) -> list[str]:
    """Why a committed group report's exit does not hold (spec p6/11 C14)."""
    problems = []
    committed = [g for g in groups.values() if g.report]
    for g in committed:
        if not g.exited:
            problems.append(f"group {g.name}'s report did not pass")
        needs = (g.report.get("group") or {}).get("needs") or {}
        for need in g.needs:
            result = needs.get(need) or {}
            if not result.get("passed") or result.get("hash") != groups[need].hash:
                problems.append(f"group {g.name}: its need {need} did not pass at {need}'s current hash")
    problems.extend(phase5_problems(root, [(f"group {g.name}", g.report) for g in committed]))
    return problems


def grouped_exit_problems(root: Path, rows: list[Row], maps: list[Mapping], mapping_ref: str | None,
                          gate_list: dict, groups: dict[str, Group], slices: dict[str, set[str]],
                          close: bool, coverage: Phase5Coverage | None = None) -> list[str]:
    """`--exit-groups`: every committed group's exit holds. `--exit` (`close`): Phase 6 closes too."""
    problems = group_exit_problems(root, groups)
    newest = newest_report(groups)
    if newest and mapping_ref != tests_commit(newest.get("commits") or {}):
        problems.append(f"the row mapping is from {short(mapping_ref)}, the newest group report ran the tests of "
                        f"{short(tests_commit(newest.get('commits') or {}))}")
    if close:
        problems.extend(f"group {g.name} has not exited" for g in groups.values() if g.report is None)
    topologies = list(gate_list.get("topologies") or ["all-in-one", "split"])
    states = grouped_states(rows, maps, groups, topologies, slices, coverage.states if coverage else None)
    for row in rows:
        for topology, s in states[row.id].items():
            if s.state == "red" or (close and s.state in ("pending", "untested")):
                waits = f" ({', '.join(s.pending)})" if s.state == "pending" else ""
                problems.append(f"{row.id} is {s.state}{waits} on {topology}")
    return problems


def main_grouped(root: Path, phase: int, check: bool, exit_groups: bool, close: bool) -> int:
    out_path = Path(f"reports/p{phase}-parity.md")
    try:
        rows, maps, mapping_ref, gate_list, groups, slices = grouped_input(root, phase)
        if gate_list.get("phase") != phase:
            raise InputError(f"acceptance/gate/p{phase}.yaml: its phase must be {phase}")
        specs = [(spec.relative_to(root).as_posix(), spec_title(spec), visible_changes(spec))
                 for spec in sorted((root / f"specs/p{phase}").glob("[0-9]*.md"))]
        coverage = phase5_coverage(root, phase, rows, groups, list(gate_list.get("topologies") or ["all-in-one", "split"]))
        text = render_grouped(rows, maps, mapping_ref, gate_list, groups, slices, specs, phase, coverage)
        problems = (grouped_exit_problems(root, rows, maps, mapping_ref, gate_list, groups, slices, close, coverage)
                    if exit_groups or close else [])
    except (InputError, KeyError, TypeError, ValueError) as error:
        print(f"parity: {error}", file=sys.stderr)
        return 2
    rc = 0
    out = root / out_path
    if check:
        current = out.read_text(encoding="utf-8") if out.exists() else None
        if current != text:
            print(f"parity: {out_path} {'is missing' if current is None else 'differs from what parity.py generates'}: "
                  f"run `python3 inventory/gen/parity.py --phase {phase}` and commit the result", file=sys.stderr)
            rc = 1
    else:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text, encoding="utf-8")
        print(f"parity: wrote {out_path}")
    for problem in problems:
        print(f"parity: exit: {problem}", file=sys.stderr)
    return 1 if problems else rc


# --- Phase 9: one ungrouped, not cumulative list (spec p9/14 R10, C12)


UNGROUPED_PHASES = {9}
LINKED_PHASE = 5


def git_show(root: Path, commit: str, path: str) -> bytes:
    """`git show <commit>:<path>` in `root`, or an InputError."""
    if not re.fullmatch(r"[0-9a-f]{40}", str(commit or "")):
        raise InputError(f"not a commit: {commit!r}")
    try:
        shown = subprocess.run(["git", "-C", str(root), "show", f"{commit}:{path}"],
                               capture_output=True, timeout=GIT_TIMEOUT)
    except (OSError, subprocess.SubprocessError) as error:
        raise InputError(f"cannot run git show {commit[:12]}:{path}: {error}") from error
    if shown.returncode != 0:
        raise InputError(f"{path} is not in commit {commit[:12]} of this checkout")
    return shown.stdout


def list_at_tests_commit(root: Path, phase: int, gate: dict) -> dict:
    """The gate list as the evidence's tests commit holds it; its hash must be every bound run's."""
    tests = (gate.get("commits") or {}).get("knDev")
    path = f"acceptance/gate/p{phase}.yaml"
    text = git_show(root, str(tests or ""), path)
    try:
        data = yaml.safe_load(text)
    except yaml.YAMLError as error:
        raise InputError(f"{path} at {short(tests)} is not YAML: {error}") from error
    if not isinstance(data, dict) or data.get("phase") != phase:
        raise InputError(f"{path} at {short(tests)} is not the Phase {phase} list")
    if "groups" in data:
        raise InputError(f"{path} at {short(tests)} has groups: Phase {phase}'s list is one list (spec p9/14 D1)")
    sha = hashlib.sha256(text).hexdigest()
    for runs in gate_runs(gate, root=root).values():
        for run in runs:
            if (run.get("list") or {}).get("sha256") != sha:
                raise InputError(f"run {run['topology']} {run['run']} ran a list of hash {short((run.get('list') or {}).get('sha256'))}, "
                                 f"not {path} at the tests commit ({short(sha)})")
    return data


@dataclass
class Phase5Coverage:
    states: dict[str, dict[str, GroupedState]]
    path: str | None = None
    commit: str | None = None


def phase5_coverage(root: Path, phase: int, rows: list[Row], groups: dict[str, Group],
                    topologies: list[str]) -> Phase5Coverage | None:
    """Explicit Phase 6 rows exercised by the matching, sealed Phase 5 pair (spec p6/11 C15)."""
    definition = root / "specs/p6/phase5-coverage.json"
    if phase != 6 or not definition.is_file():
        return None
    config = read_json(definition, "earlier-phase row coverage")
    if not isinstance(config, dict):
        raise InputError(f"{definition.relative_to(root)}: expected a coverage object")
    ids = config.get("rows")
    if not isinstance(ids, list) or not ids or any(not isinstance(row, str) for row in ids):
        raise InputError(f"{definition.relative_to(root)}: expected a non-empty list of row ids")
    selected = [row for row in rows if row.id in ids]
    if len(ids) != len(set(ids)) or {row.id for row in selected} != set(ids):
        raise InputError(f"{definition.relative_to(root)}: duplicate or unknown Phase 6 row")
    required_files = config.get("requiredFiles", {})
    if (not isinstance(required_files, dict) or any(row not in ids or not isinstance(files, list)
            or not files or any(not isinstance(file, str) for file in files) or len(set(files)) != len(files)
            for row, files in required_files.items())):
        raise InputError(f"{definition.relative_to(root)}: invalid requiredFiles coverage")
    pending = {row.id: {t: GroupedState("pending", ["phase-5"], pending=["phase-5"])
                        for t in topologies} for row in selected}
    newest = newest_report(groups)
    if newest is None or phase5_problems(root, [("earlier-phase row coverage", newest)]):
        return Phase5Coverage(pending)
    platform_hash, _ = load_platform_hash(root)
    data = find_distribution(root, newest["distribution"]["sha256"], tests_commit(newest["commits"]))
    wanted = platform_hash(data, root, 5)
    for path in phase5_reports(root):
        gate = read_json(path, "the Phase 5 gate result")
        if not gate.get("passed"):
            continue
        distribution = find_distribution(root, gate["distribution"]["sha256"], tests_commit(gate["commits"]))
        if platform_hash(distribution, root, 5) != wanted:
            continue
        runs = gate_runs(gate, root=root)
        list_at_tests_commit(root, 5, gate)
        commit = tests_commit(gate["commits"])
        # Only tracked suite READMEs at the exact tested commit can map its cases.
        try:
            names = subprocess.run(["git", "-C", str(root), "ls-tree", "-r", "--name-only", commit, "--", "acceptance"],
                                   capture_output=True, check=True, timeout=GIT_TIMEOUT, text=True).stdout.splitlines()
        except (OSError, subprocess.SubprocessError) as error:
            raise InputError(f"cannot list acceptance READMEs at {short(commit)}: {error}") from error
        from extract_acceptance import extract as extract_acceptance

        with tempfile.TemporaryDirectory() as tmp:
            checkout = Path(tmp)
            for name in names:
                if re.fullmatch(r"acceptance/[^/]+/README\.md", name):
                    readme = checkout / name
                    readme.parent.mkdir(parents=True, exist_ok=True)
                    readme.write_bytes(git_show(root, commit, name))
            maps = mapping_items(extract_acceptance(checkout), ("kn-dev:",), f"acceptance READMEs at {short(commit)}")
        states = row_states(selected, maps, runs)
        for row, files in required_files.items():
            mapped = [m for m in maps if row in m.rows]
            for topology, pair in runs.items():
                state = states[row][topology]
                for file in files:
                    if any(not any(c.get("gate") and c.get("file") == file and any(m.covers(c) for m in mapped)
                                   for c in run.get("cases") or []) for run in pair):
                        state.not_passed.append(f"{file}: required mapped case coverage missing from a Phase 5 run")
                        state.state = "red"
        inherited = {row.id: {t: GroupedState(state.state, ["phase-5"], state.gate_cases, state.not_passed)
                              for t, state in states[row.id].items()} for row in selected}
        return Phase5Coverage(inherited, path.relative_to(root).as_posix(), commit)
    return Phase5Coverage(pending)


def main_ungrouped(root: Path, phase: int, check: bool, exit_: bool) -> int:
    gate_path = Path(f"reports/p{phase}-gate.json")
    out_path = Path(f"reports/p{phase}-parity.md")
    try:
        rows = phase_rows(root / FEATURES, phase, first=phase)
        maps = mappings(root / f"reports/p{phase}-acceptance-tests.json", ("kn-dev:",))
        mapping_ref = read_json(root / f"reports/p{phase}-acceptance-meta.json", "the acceptance mapping's meta").get("refSha")
        gate = read_json(root / gate_path, "the gate result")
        if gate.get("phase") != phase or any(run.get("phase") != phase for run in gate.get("runs", [])):
            raise InputError(f"{gate_path}: gate and run phases must match requested Phase {phase}")
        if "group" in gate:
            raise InputError(f"{gate_path}: Phase {phase}'s gate is not grouped")
        if any("knAcceptance" in (result.get("commits") or {}) for result in [gate, *gate.get("runs", [])]):
            raise InputError(f"{gate_path}: later-phase acceptance must come from its exact kn-dev tests commit")
        list_at_tests_commit(root, phase, gate)
        specs = [(spec.relative_to(root).as_posix(), spec_title(spec), visible_changes(spec))
                 for spec in sorted((root / f"specs/p{phase}").glob("[0-9]*.md"))]
        text = render(rows, maps, mapping_ref, gate, specs, phase, cumulative=False, root=root)
        problems = []
        if exit_:
            problems = exit_problems(rows, maps, mapping_ref, gate, root=root)
            problems.extend(phase5_problems(root, [(f"the Phase {phase} gate", gate)]))
    except (InputError, KeyError, TypeError, ValueError) as error:
        print(f"parity: {error}", file=sys.stderr)
        return 2
    rc = 0
    out = root / out_path
    if check:
        current = out.read_text(encoding="utf-8") if out.exists() else None
        if current != text:
            print(f"parity: {out_path} {'is missing' if current is None else 'differs from what parity.py generates'}: "
                  f"run `python3 inventory/gen/parity.py --phase {phase}` and commit the result", file=sys.stderr)
            rc = 1
    else:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text, encoding="utf-8")
        print(f"parity: wrote {out_path}")
    for problem in problems:
        print(f"parity: exit: {problem}", file=sys.stderr)
    return 1 if problems else rc


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--root", type=Path, default=ROOT, help="the kn-dev checkout (default: this one)")
    parser.add_argument("--phase", type=int, default=PHASE, help="report this phase and every earlier phase (default: 1)")
    parser.add_argument("--check", action="store_true", help="compare with the committed report instead of writing it")
    parser.add_argument("--exit", action="store_true", help="fail unless the gate passed and no Phase 1 row is red or untested")
    parser.add_argument("--exit-groups", action="store_true",
                        help=f"Phase {GROUPED_PHASE}+: fail unless every committed group report's exit holds (spec p6/11 C14)")
    args = parser.parse_args(argv)
    if args.phase < 1:
        parser.error("--phase must be a positive integer")
    root = args.root
    phase = args.phase
    if phase in UNGROUPED_PHASES:
        if args.exit_groups:
            parser.error(f"--exit-groups: Phase {phase}'s list has no groups (spec p9/14 D1)")
        return main_ungrouped(root, phase, args.check, args.exit)
    if phase >= GROUPED_PHASE:
        return main_grouped(root, phase, args.check, args.exit_groups, args.exit)
    if args.exit_groups:
        parser.error(f"--exit-groups needs --phase {GROUPED_PHASE} or later: earlier lists have no groups")
    gate_path = Path(f"reports/p{phase}-gate.json")
    acceptance_path = Path(f"reports/p{phase}-acceptance-tests.json")
    meta_path = Path(f"reports/p{phase}-acceptance-meta.json")
    out_path = Path(f"reports/p{phase}-parity.md")
    try:
        rows = phase_rows(root / FEATURES, phase)
        maps = mappings(root / acceptance_path, ("kn-dev:",) if phase > 1 else (ID_PREFIX, "kn-dev:"))
        mapping_ref = read_json(root / meta_path, "the acceptance mapping's meta").get("refSha")
        gate = read_json(root / gate_path, "the gate result")
        if gate.get("phase") != phase or any(run.get("phase") != phase for run in gate.get("runs", [])):
            raise InputError(f"{gate_path}: gate and run phases must match requested Phase {phase}")
        if phase > 1 and any("knAcceptance" in (result.get("commits") or {}) for result in [gate, *gate.get("runs", [])]):
            raise InputError(f"{gate_path}: later-phase acceptance must come from its exact kn-dev tests commit")
        specs = [(spec.relative_to(root).as_posix(), spec_title(spec), visible_changes(spec))
                 for n in range(1, phase + 1) for spec in sorted((root / f"specs/p{n}").glob("[0-9]*.md"))]
        text = render(rows, maps, mapping_ref, gate, specs, phase, root=root)
        problems = exit_problems(rows, maps, mapping_ref, gate, root=root) if args.exit else []
    except (InputError, KeyError, TypeError, ValueError) as error:
        print(f"parity: {error}", file=sys.stderr)
        return 2
    rc = 0
    out = root / out_path
    if args.check:
        current = out.read_text(encoding="utf-8") if out.exists() else None
        if current != text:
            print(f"parity: {out_path} {'is missing' if current is None else 'differs from what parity.py generates'}: "
                  f"run `python3 inventory/gen/parity.py --phase {phase}` and commit the result", file=sys.stderr)
            rc = 1
    else:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text, encoding="utf-8")
        print(f"parity: wrote {out_path}")
    for problem in problems:
        print(f"parity: exit: {problem}", file=sys.stderr)
    return 1 if problems else rc


if __name__ == "__main__":
    sys.exit(main())
