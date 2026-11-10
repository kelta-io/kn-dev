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
import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

import yaml

from official_execution import verify as verify_execution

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


def phase_rows(features_path: Path, phase: int = PHASE) -> list[Row]:
    try:
        raw = yaml.safe_load(features_path.read_text(encoding="utf-8"))
    except OSError as error:
        raise InputError(f"cannot read {features_path}: {error.strerror}") from error
    if not isinstance(raw, list):
        raise InputError(f"{features_path} is not a list of rows")
    rows = []
    for item in raw:
        target = (item.get("target") or {}).get("phase") if isinstance(item, dict) else None
        if type(target) is not int or not 1 <= target <= phase:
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
        raise InputError(f"{features_path} has no row through Phase {phase}")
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



def gate_runs(gate: dict) -> dict[str, list[dict]]:
    """Each topology's run verdicts the gate result rests on, by run number."""
    if gate.get("kind") != "gate":
        raise InputError("the gate result's kind is not `gate`")
    index = {}
    for run in gate.get("runs") or []:
        try:
            verify_execution(run)
        except ValueError as error:
            raise InputError(str(error)) from error
        workflow = run.get("workflow") or {}
        index[(run["topology"], str(workflow.get("runId")), int(workflow.get("attempt", 0)), int(run["run"]))] = run
    out = {}
    for topology, result in sorted((gate.get("topologies") or {}).items()):
        runs = []
        for ref in result.get("runs") or []:
            key = run_key(topology, ref)
            if key not in index:
                raise InputError(f"the gate result names run {key} of {topology}, but has no verdict for it")
            runs.append(index[key])
        out[topology] = sorted(runs, key=lambda r: (r["run"], r["workflow"]["runId"], r["workflow"]["attempt"]))
        if gate.get("phase", 1) >= 2 and result.get("passed"):
            if (len(runs) != 2 or {r["run"] for r in runs} != {1, 2}
                    or not all(r.get("passed") for r in runs)
                    or any(ref.get("passed") != r.get("passed") for ref, r in zip(result["runs"], runs))
                    or any(r.get("phase") != gate["phase"] for r in runs)
                    or any(r.get("distribution") != gate.get("distribution") or r.get("commits") != gate.get("commits") for r in runs)
                    or runs[0].get("workflow") != runs[1].get("workflow")
                    or runs[0].get("list") != runs[1].get("list")):
                raise InputError(f"passing Phase {gate['phase']} topology lacks two matching sealed passing runs")
    if gate.get("phase", 1) >= 2 and gate.get("passed"):
        if (set(out) != {"all-in-one", "split"}
                or not all(result.get("passed") for result in gate["topologies"].values())
                or len({r.get("list", {}).get("sha256") for selected in out.values() for r in selected}) != 1):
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


def render(rows: list[Row], maps: list[Mapping], mapping_ref: str | None, gate: dict,
           specs: list[tuple[str, str, list[Change]]], phase: int = PHASE) -> str:
    runs_by_topology = gate_runs(gate)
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
    add("Generated by `inventory/gen/parity.py` from `inventory/features.yaml`, "
        f"`reports/p{phase}-acceptance-tests.json` ({mapping_repo} `{short(mapping_ref)}`), `reports/p{phase}-gate.json` "
        f"and the §3 tables of {spec_paths}. Do not edit it: CI regenerates it and fails on a difference (spec p1/12).")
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
    add("### Images")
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

    # 2. The cases
    add("## 2. The cases")
    add("")
    add("Gate cases passed of gate cases, per suite, topology and run.")
    add("")
    columns = [(run["topology"], run["run"]) for run in all_runs]
    suites: dict[str, str] = {}
    for run in all_runs:
        for suite in run.get("suites") or []:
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
    add("### Exclusions")
    add("")
    exclusions: dict[str, dict] = {}
    for run in all_runs:
        for use in run.get("exclusions") or []:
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

    # 3. The Phase 1 rows
    add("## 3. The Phase 1 rows" if phase == 1 else f"## 3. The rows through Phase {phase}")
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
    scope = "a Phase 1 spec" if phase == 1 else f"a spec from Phase 1 through Phase {phase}"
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


def exit_problems(rows: list[Row], maps: list[Mapping], mapping_ref: str | None, gate: dict) -> list[str]:
    """Why Phase 1's Exit does not hold (spec p1/12 → Exit 1 and 2, R27); empty when it does."""
    problems = []
    if not gate.get("passed"):
        problems.append("the gate did not pass")
    runs_by_topology = gate_runs(gate)
    commits = gate.get("commits") or {}
    if mapping_ref != tests_commit(commits):
        problems.append(f"the row mapping is from {short(mapping_ref)}, the gate ran the tests of {short(tests_commit(commits))}")
    states = row_states(rows, maps, runs_by_topology)
    for row in rows:
        for topology, s in states[row.id].items():
            if s.state in ("red", "untested"):
                problems.append(f"{row.id} is {s.state} on {topology}")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--root", type=Path, default=ROOT, help="the kn-dev checkout (default: this one)")
    parser.add_argument("--phase", type=int, default=PHASE, help="report this phase and every earlier phase (default: 1)")
    parser.add_argument("--check", action="store_true", help="compare with the committed report instead of writing it")
    parser.add_argument("--exit", action="store_true", help="fail unless the gate passed and no Phase 1 row is red or untested")
    args = parser.parse_args(argv)
    if args.phase < 1:
        parser.error("--phase must be a positive integer")
    root = args.root
    phase = args.phase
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
        text = render(rows, maps, mapping_ref, gate, specs, phase)
        problems = exit_problems(rows, maps, mapping_ref, gate) if args.exit else []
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
