#!/usr/bin/env python3
"""The org-tree isolation report, generated from a Phase 9 gate's evidence (kn-dev spec p9/14 C11, R32–R37).

Usage (from the kn-dev root):

    python3 inventory/gen/isolation.py lint --listing <report.json>...  # the working catalog (R33)
    python3 inventory/gen/isolation.py generate                # reports/org-tree-isolation.md (R34, R35)
    python3 inventory/gen/isolation.py generate --release V    # reports/releases/V/org-tree-isolation.md (R37)
    python3 inventory/gen/isolation.py --check                 # every committed report regenerates (R36)

The claims catalog `acceptance/org-tree/isolation.yaml` (schema `isolation.schema.json`) says what is
claimed; this file only decides whether a gate run proves it, and refuses to write a report otherwise.

`lint` judges the working tree: the catalog against its schema and its closed lists (every surface,
attempt, session item and mechanism has a claim; a surface claim names a sibling-blind and an
ancestor-sees case, or a `refused` one with `rootOnly`), every case id against the Playwright
listings given (`playwright test --list --reporter=json` of each suite folder the catalog names, at
KN_PHASE=9, KN_SLICES unset) and against `acceptance/gate/p9.yaml` (an entry selects it, no exclusion
takes it), and every operation of `kn-protocol/generated/tree-operations.json` tagged `reach`, `self`
or `subtree-admin` against the claims' and `notClaimed`'s operations.

`generate` reads only the evidence: the gate result (`reports/p9-gate.json`, or
`reports/releases/<V>/p9-gate.json`); the catalog, its schema and `p9.yaml` at the evidence's tests
commit (`commits.knDev`, with `git show`); and `tree-operations.json` at the distribution's
`platform.commit` (the distribution found by its SHA-256, `parity.find_distribution`), which must equal
the tests commit's copy. It refuses a gate that did not pass, a list whose hash is not the bound runs',
and a claim whose case did not pass in each run of the bound pair per topology (`parity.gate_runs`).
No clock, host or working-tree file enters the output.

`--check` regenerates the exit's report and every release's from their own committed evidence and
fails on a difference, on a report without its evidence, and on evidence without its report.

Python 3.12, PyYAML and jsonschema (scripts/requirements-distribution.txt). Exit status: 0 done,
1 `--check` or `lint` failed, 2 bad input or a refusal.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator

sys.path.insert(0, str(Path(__file__).resolve().parent))

from parity import GIT_TIMEOUT, InputError, find_distribution, gate_runs  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
PHASE = 9
CATALOG = "acceptance/org-tree/isolation.yaml"
SCHEMA = "acceptance/org-tree/isolation.schema.json"
LIST = "acceptance/gate/p9.yaml"
OPERATIONS = "kn-protocol/generated/tree-operations.json"
GATE = Path("reports/p9-gate.json")
REPORT = Path("reports/org-tree-isolation.md")
RELEASES = Path("reports/releases")
RELEASE_GATE = "p9-gate.json"
RELEASE_REPORT = "org-tree-isolation.md"
VERSION_RE = re.compile(r"^[0-9]{4}\.[0-9]{1,2}\.[0-9]+$")

SEP = " › "
OPEN_SCOPES = ("reach", "self", "subtree-admin")
SCOPES = (*OPEN_SCOPES, "root-only", "public")
KIND_LISTS = {"surface": "surface", "attempt": "attempt", "session": "session"}
KIND_TITLES = {"surface": "What is isolated", "attempt": "Escalation attempts", "session": "Sessions"}


# --- inputs


def git_show(root: Path, commit: str, path: str) -> bytes:
    """`git show <commit>:<path>` in `root`; an InputError when the commit or the file is missing."""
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


def load_yaml(data: bytes | str, what: str):
    try:
        return yaml.safe_load(data)
    except yaml.YAMLError as error:
        raise InputError(f"{what} is not YAML: {error}") from error


def load_json(data: bytes | str, what: str):
    try:
        return json.loads(data)
    except json.JSONDecodeError as error:
        raise InputError(f"{what} is not JSON: {error}") from error


def read_file(path: Path, what: str) -> bytes:
    try:
        return path.read_bytes()
    except OSError as error:
        raise InputError(f"cannot read {what} {path}: {error.strerror}") from error


# --- the catalog


def closed_lists(schema: dict) -> dict[str, list[str]]:
    """The schema's closed lists: surface, attempt, session and mechanism."""
    defs = schema.get("$defs") or {}
    try:
        return {name: list(defs[name]["enum"]) for name in ("surface", "attempt", "session", "mechanism")}
    except KeyError as error:
        raise InputError(f"the catalog schema has no closed list {error}") from error


def operations_of(tree_operations: dict) -> list[dict]:
    ops = tree_operations.get("operations") if isinstance(tree_operations, dict) else None
    if not isinstance(ops, list):
        raise InputError(f"{OPERATIONS} has no `operations` list")
    return ops


def op_key(op: dict) -> str:
    return f"{op.get('method')} {op.get('pattern')}"


def op_scope(op: dict) -> str | None:
    return (op.get("tree") or {}).get("scope")


def resolve(ref: str, ops: list[dict]) -> list[dict]:
    """The operations a catalog reference names: a `file` path names every operation of that file."""
    if "/" in ref:
        return [op for op in ops if op.get("file") == ref]
    return [op for op in ops if op.get("operationId") == ref]


def catalog_problems(catalog, schema: dict, ops: list[dict]) -> list[str]:
    """Everything wrong with a catalog against its schema, its closed lists and the operations (R32, R33)."""
    validator = Draft202012Validator(schema)
    problems = [f"{CATALOG}: {'/'.join(str(p) for p in e.absolute_path) or '(top)'}: {e.message}"
                for e in sorted(validator.iter_errors(catalog), key=lambda e: list(map(str, e.absolute_path)))]
    if problems:
        return problems
    lists = closed_lists(schema)
    claims = catalog["claims"]
    seen_ids: set[str] = set()
    for claim in claims:
        if claim["id"] in seen_ids:
            problems.append(f"claim {claim['id']}: the id is used twice")
        seen_ids.add(claim["id"])
    for entry in catalog["notClaimed"]:
        if entry["id"] in seen_ids:
            problems.append(f"notClaimed {entry['id']}: the id is a claim's too")
        seen_ids.add(entry["id"])
    for kind, list_name in KIND_LISTS.items():
        for item in lists[list_name]:
            if not any(c["kind"] == kind and c["item"] == item for c in claims):
                problems.append(f"the {kind} {item} has no claim")
    for claim in claims:
        name = f"claim {claim['id']}"
        roles = {case["role"] for case in claim["cases"]}
        others = [c["id"] for c in claims if c is not claim and c["kind"] == claim["kind"] and c["item"] == claim["item"]]
        if others:
            problems.append(f"{name}: the {claim['kind']} {claim['item']} also has claim {others[0]}")
        if claim["kind"] == "surface":
            if claim.get("rootOnly"):
                if "refused" not in roles:
                    problems.append(f"{name}: a rootOnly surface needs a `refused` case")
            elif not {"sibling-blind", "ancestor-sees"} <= roles:
                problems.append(f"{name}: a surface claim needs a sibling-blind and an ancestor-sees case, "
                                "or a rootOnly reason and a refused case")
        elif claim["kind"] == "attempt" and "refused" not in roles:
            problems.append(f"{name}: an attempt needs a `refused` case")
        elif claim["kind"] == "session" and "follows" not in roles:
            problems.append(f"{name}: a session item needs a `follows` case")
        pairs = [(case["id"], case["role"]) for case in claim["cases"]]
        if len(pairs) != len(set(pairs)):
            problems.append(f"{name}: a case is named twice with one role")
    named: dict[str, list[str]] = {}
    for owner, refs in [(f"claim {c['id']}", c.get("operations") or []) for c in claims] + \
                       [(f"notClaimed {n['id']}", n.get("operations") or []) for n in catalog["notClaimed"]]:
        for ref in refs:
            found = resolve(ref, ops)
            if not found:
                problems.append(f"{owner}: {ref} names no operation of {OPERATIONS}")
            for op in found:
                named.setdefault(op_key(op), []).append(owner)
    for op in ops:
        if op_scope(op) in OPEN_SCOPES and op_key(op) not in named:
            problems.append(f"{op.get('operationId')} ({op_key(op)}, {op.get('file')}) is tagged {op_scope(op)}: "
                            "no surface claim or notClaimed entry names it")
    return problems


def claim_cases(catalog: dict) -> list[str]:
    """Every case id the claims name, in first-named order."""
    out: list[str] = []
    for claim in catalog["claims"]:
        for case in claim["cases"]:
            if case["id"] not in out:
                out.append(case["id"])
    return out


# --- lint: the working catalog against the suites and the list (R33)


def listing_cases(report: dict) -> dict[str, list[str]]:
    """A Playwright JSON listing's case ids ('<dir>/<testDir>/<file> › <describe…> › <title>') and tags."""
    root_dir = str((report.get("config") or {}).get("rootDir") or "").replace("\\", "/").rstrip("/")
    at = root_dir.rfind("/acceptance/")
    if at < 0 and not root_dir.startswith("acceptance/"):
        raise InputError(f"a listing's rootDir {root_dir!r} is not a folder of acceptance/")
    base = root_dir[at + 1:] if at >= 0 else root_dir
    out: dict[str, list[str]] = {}

    def walk(node: dict, titles: list[str]) -> None:
        for spec in node.get("specs") or []:
            out[f"{base}/{spec['file']}{SEP}{SEP.join([*titles, spec['title']])}"] = list(spec.get("tags") or [])
        for child in node.get("suites") or []:
            nested = titles if child.get("file") and child.get("title") == child.get("file") else [*titles, child["title"]]
            walk(child, nested)

    for top in report.get("suites") or []:
        walk(top, [])
    return out


def exclusion_pattern(pattern: str) -> re.Pattern:
    """`acceptance/gate/lib/list.mjs` `patternOf`: '*' matches any text."""
    return re.compile("^" + ".*".join(re.escape(part) for part in pattern.split("*")) + "$", re.S)


def selected_by(gate_list: dict, case_id: str, tags: list[str]) -> list[str]:
    """The entries of a gate list whose folder, files and grep select the case."""
    file, _, title = case_id.partition(SEP)
    grep_text = " ".join([file, *title.split(SEP), *(f"@{t}" for t in tags)])
    out = []
    for entry in gate_list.get("suites") or []:
        if "probes" in entry:
            continue
        test_dir = entry.get("testDir", "tests")
        base = entry["dir"] if test_dir == "." else f"{entry['dir']}/{test_dir}"
        if not file.startswith(f"{base}/"):
            continue
        if entry.get("files") and file[len(entry["dir"]) + 1:] not in entry["files"]:
            continue
        if "grep" in entry and not re.search(entry["grep"], grep_text):
            continue
        if "grepInvert" in entry and re.search(entry["grepInvert"], grep_text):
            continue
        out.append(entry["id"])
    return out


def lint(root: Path, listings: list[Path]) -> list[str]:
    catalog = load_yaml(read_file(root / CATALOG, "the catalog"), CATALOG)
    schema = load_json(read_file(root / SCHEMA, "the catalog schema"), SCHEMA)
    ops = operations_of(load_json(read_file(root / OPERATIONS, "the operation scopes"), OPERATIONS))
    problems = catalog_problems(catalog, schema, ops)
    if problems:
        return problems
    gate_list = load_yaml(read_file(root / LIST, "the gate list"), LIST)
    if not isinstance(gate_list, dict) or gate_list.get("phase") != PHASE:
        return [f"{LIST} is not the Phase {PHASE} list"]
    listed: dict[str, list[str]] = {}
    for path in listings:
        listed.update(listing_cases(load_json(read_file(path, "a Playwright listing"), str(path))))
    for case_id in claim_cases(catalog):
        if case_id not in listed:
            problems.append(f"{case_id}: no listing holds this case (playwright test --list at KN_PHASE={PHASE})")
            continue
        if not selected_by(gate_list, case_id, listed[case_id]):
            problems.append(f"{case_id}: {LIST} selects no such case")
            continue
        excluded = [e["case"] for e in gate_list.get("exclude") or [] if exclusion_pattern(str(e["case"])).match(case_id)]
        if excluded:
            problems.append(f"{case_id}: {LIST} excludes it ({excluded[0]}), so it proves nothing")
    return problems


# --- generate: the report from the evidence (R34, R35)


def bound_cases(runs_by_topology: dict[str, list[dict]]) -> dict[str, list[dict[str, dict]]]:
    """Per topology, the gate cases of each bound run by id."""
    return {t: [{c["id"]: c for c in run.get("cases") or []} for run in runs] for t, runs in runs_by_topology.items()}


def evidence(root: Path, gate: dict) -> tuple[dict, dict, dict[str, list[dict]], list[dict], str, str]:
    """The evidence a report rests on: (catalog, schema, bound runs, operations, list sha256, platform commit).

    Refuses (InputError) unless it proves every claim."""
    if gate.get("kind") != "gate" or gate.get("phase") != PHASE:
        raise InputError(f"the gate result is not a Phase {PHASE} gate result")
    if "group" in gate:
        raise InputError(f"the Phase {PHASE} gate is not grouped (spec p9/14 D1); this result judges a group")
    if not gate.get("passed"):
        raise InputError(f"the gate did not pass: no isolation report is written from a gate that did not pass")
    runs_by_topology = gate_runs(gate)
    commits = gate.get("commits") or {}
    if "knAcceptance" in commits:
        raise InputError("Phase 9 acceptance must come from its exact kn-dev tests commit")
    tests = str(commits.get("knDev") or "")
    list_bytes = git_show(root, tests, LIST)
    list_sha = hashlib.sha256(list_bytes).hexdigest()
    gate_list = load_yaml(list_bytes, f"{LIST} at {tests[:12]}")
    if not isinstance(gate_list, dict) or gate_list.get("phase") != PHASE or "groups" in gate_list:
        raise InputError(f"{LIST} at {tests[:12]} is not the ungrouped Phase {PHASE} list")
    for runs in runs_by_topology.values():
        for run in runs:
            if (run.get("list") or {}).get("sha256") != list_sha:
                raise InputError(f"run {run['topology']} {run['run']} ran a list of hash "
                                 f"{str((run.get('list') or {}).get('sha256'))[:12]}, not {LIST} at the tests commit "
                                 f"({list_sha[:12]})")
    catalog = load_yaml(git_show(root, tests, CATALOG), f"{CATALOG} at {tests[:12]}")
    schema = load_json(git_show(root, tests, SCHEMA), f"{SCHEMA} at {tests[:12]}")
    sha = (gate.get("distribution") or {}).get("sha256")
    distribution = find_distribution(root, sha)
    if not isinstance(distribution, dict) or not isinstance(distribution.get("platform"), dict):
        raise InputError(f"the gate's distribution.yaml (sha256 {str(sha)[:12]}) is not in this checkout's history")
    platform = str(distribution["platform"].get("commit") or "")
    at_platform = git_show(root, platform, OPERATIONS)
    if git_show(root, tests, OPERATIONS) != at_platform:
        raise InputError(f"{OPERATIONS} differs between the platform commit {platform[:12]} and the tests commit "
                         f"{tests[:12]}: the sweep read one, the images were built from the other")
    ops = operations_of(load_json(at_platform, f"{OPERATIONS} at {platform[:12]}"))
    problems = catalog_problems(catalog, schema, ops)
    if problems:
        raise InputError(f"{CATALOG} at {tests[:12]}: " + "; ".join(problems))
    untagged = [op_key(op) for op in ops if op_scope(op) not in SCOPES]
    if untagged:
        raise InputError(f"{OPERATIONS} at {platform[:12]} has operations without a scope: {', '.join(untagged)}")
    per_run = bound_cases(runs_by_topology)
    for case_id in claim_cases(catalog):
        for topology, runs in per_run.items():
            for number, cases in enumerate(runs, start=1):
                found = cases.get(case_id)
                if found is None:
                    raise InputError(f"a claim's case is missing from run {number} on {topology}: {case_id}")
                if not found.get("gate"):
                    raise InputError(f"a claim's case is not a gate case in run {number} on {topology}: {case_id}")
                if found.get("outcome") != "passed":
                    raise InputError(f"a claim's case did not pass in run {number} on {topology} "
                                     f"({found.get('outcome')}): {case_id}")
    return catalog, schema, runs_by_topology, ops, list_sha, platform


def cell(text) -> str:
    return str(text).replace("|", "\\|").replace("\n", " ")


def case_title(case_id: str) -> str:
    """A case as the report names it: its file's name and its title path."""
    file, _, title = case_id.partition(SEP)
    return f"`{file.rsplit('/', 1)[-1]}` › {title}"


def render(gate: dict, catalog: dict, runs_by_topology: dict[str, list[dict]], ops: list[dict], list_sha: str,
           platform: str, release: str | None = None) -> str:
    topologies = list(runs_by_topology)
    lines: list[str] = []
    add = lines.append
    title = "# Org-tree isolation report" + (f": platform v{release}" if release else "")
    add(title)
    add("")
    source = (f"`reports/releases/{release}/p9-gate.json`" if release else "`reports/p9-gate.json`")
    add(f"Generated by `inventory/gen/isolation.py` from {source}, and from `{CATALOG}` and `{LIST}` at the gate's "
        f"tests commit and `{OPERATIONS}` at its platform commit. Do not edit it: CI regenerates it and fails on a "
        "difference (kn-dev spec p9/14 R34–R36). The claims are the reviewed catalog's; whether each is proved, and "
        "every fact about the run, comes from the gate's evidence.")
    add("")

    # 1. The run
    dist = gate.get("distribution") or {}
    add("## 1. The run")
    add("")
    add(f"- Platform commit: `{platform}`")
    if release:
        add(f"- Release: platform v{release}")
    add(f"- Distribution: `{cell(dist.get('name', '?'))}`, `distribution.yaml` sha256 `{dist.get('sha256', '?')}`")
    add(f"- Gate list: `{LIST}` sha256 `{list_sha}`")
    add(f"- Tests commit: `{(gate.get('commits') or {}).get('knDev', '?')}`")
    add("")
    add("Every case named below passed in both runs of one consecutive pair on each topology, each run from fresh "
        "volumes and fixtures.")
    add("")
    add("| Topology | Run | Workflow run | Attempt |")
    add("|---|---:|---|---:|")
    for topology in topologies:
        for run in runs_by_topology[topology]:
            wf = run.get("workflow") or {}
            ref = f"[{wf.get('runId')}]({wf['url']})" if wf.get("url") else f"{wf.get('runId')}"
            add(f"| {topology} | {run['run']} | {ref} | {wf.get('attempt')} |")
    add("")

    # 2. The model
    add("## 2. The model in brief")
    add("")
    add(str(catalog["preamble"]).strip())
    add("")

    # 3–5. The claims
    numbers = {"surface": 3, "attempt": 4, "session": 5}
    for kind in ("surface", "attempt", "session"):
        add(f"## {numbers[kind]}. {KIND_TITLES[kind]}")
        add("")
        add("| Item | Claim | Mechanisms | Spec rules | Cases | " + " | ".join(topologies) + " |")
        add("|---|---|---|---|---|" + "---|" * len(topologies))
        for claim in [c for c in catalog["claims"] if c["kind"] == kind]:
            statement = claim["statement"] + (f" Root only: {claim['rootOnly']}" if claim.get("rootOnly") else "")
            cases = "; ".join(f"{case_title(c['id'])} ({c['role']})" for c in claim["cases"])
            marks = ["proved"] * len(topologies)
            add(f"| `{claim['item']}` | {cell(statement)} | {', '.join(f'`{m}`' for m in claim['mechanisms'])} | "
                f"{cell(', '.join(claim['rules']))} | {cell(cases)} | " + " | ".join(marks) + " |")
        add("")

    # 6. How
    add("## 6. How")
    add("")
    for mechanism, text in catalog["mechanisms"].items():
        add(f"- **`{mechanism}`**: {str(text).strip()}")
    add("")
    add(f"Operation scopes of `{OPERATIONS}` at the platform commit:")
    add("")
    add("| Scope | Operations |")
    add("|---|---:|")
    for scope in SCOPES:
        add(f"| `{scope}` | {sum(1 for op in ops if op_scope(op) == scope)} |")
    add(f"| untagged | {sum(1 for op in ops if op_scope(op) not in SCOPES)} |")
    add("")

    # 7. Not claimed
    add("## 7. What is not claimed")
    add("")
    for entry in catalog["notClaimed"]:
        add(f"- {str(entry['statement']).strip()} {str(entry['reason']).strip()}")
    add("")

    # 8. The case index
    add("## 8. The case index")
    add("")
    columns = [(t, run["run"]) for t in topologies for run in runs_by_topology[t]]
    per_run = bound_cases(runs_by_topology)
    add("| Case | " + " | ".join(f"{t} {n}" for t, n in columns) + " |")
    add("|---|" + "---|" * len(columns))
    for case_id in sorted(claim_cases(catalog)):
        outcomes = [str(per_run[t][i][case_id]["outcome"]) for t in topologies for i in range(len(per_run[t]))]
        add(f"| {cell(case_title(case_id))} | " + " | ".join(outcomes) + " |")
    return "\n".join(lines).rstrip("\n") + "\n"


def generate_text(root: Path, gate_path: Path, release: str | None = None) -> str:
    gate = load_json(read_file(gate_path, "the gate result"), str(gate_path))
    catalog, _, runs_by_topology, ops, list_sha, platform = evidence(root, gate)
    return render(gate, catalog, runs_by_topology, ops, list_sha, platform, release)


def paths_of(release: str | None) -> tuple[Path, Path]:
    if release is None:
        return GATE, REPORT
    if not VERSION_RE.fullmatch(release):
        raise InputError(f"--release {release!r} is not a platform version (YYYY.M.n)")
    return RELEASES / release / RELEASE_GATE, RELEASES / release / RELEASE_REPORT


def check(root: Path) -> list[str]:
    """Every committed report regenerates byte for byte from its own committed evidence (R36)."""
    pairs: list[tuple[str | None, Path, Path]] = [(None, GATE, REPORT)]
    releases = root / RELEASES
    if releases.is_dir():
        for folder in sorted(p for p in releases.iterdir() if p.is_dir()):
            pairs.append((folder.name, RELEASES / folder.name / RELEASE_GATE, RELEASES / folder.name / RELEASE_REPORT))
    problems = []
    for release, gate_path, report_path in pairs:
        has_gate, has_report = (root / gate_path).is_file(), (root / report_path).is_file()
        if not has_gate and not has_report:
            continue
        if not has_gate:
            problems.append(f"{report_path} has no gate evidence beside it ({gate_path})")
            continue
        if not has_report:
            problems.append(f"{gate_path} has no isolation report beside it: run `python3 inventory/gen/isolation.py "
                            f"generate{f' --release {release}' if release else ''}`")
            continue
        if release is not None and not VERSION_RE.fullmatch(release):
            problems.append(f"{RELEASES / release} is not a platform version folder")
            continue
        text = generate_text(root, root / gate_path, release)
        if (root / report_path).read_text(encoding="utf-8") != text:
            problems.append(f"{report_path} differs from what isolation.py generates from {gate_path}")
    return problems


# --- main


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--root", type=Path, default=ROOT, help="the kn-dev checkout (default: this one)")
    parser.add_argument("--check", action="store_true", help="regenerate every committed report and compare")
    sub = parser.add_subparsers(dest="command")
    p_gen = sub.add_parser("generate", help="write the isolation report from the gate evidence")
    p_gen.add_argument("--release", help="a release's report: reports/releases/<version>/")
    p_lint = sub.add_parser("lint", help="check the working catalog")
    p_lint.add_argument("--listing", type=Path, action="append", default=[],
                        help="a `playwright test --list --reporter=json` report (repeat per suite folder)")
    args = parser.parse_args(argv)
    root = args.root
    if args.check == (args.command is not None):
        parser.error("give one of --check, generate or lint")
    try:
        if args.check:
            problems = check(root)
            for problem in problems:
                print(f"isolation: {problem}", file=sys.stderr)
            return 1 if problems else 0
        if args.command == "lint":
            if not args.listing:
                parser.error("lint needs at least one --listing")
            problems = lint(root, args.listing)
            for problem in problems:
                print(f"isolation: lint: {problem}", file=sys.stderr)
            return 1 if problems else 0
        gate_path, report_path = paths_of(args.release)
        text = generate_text(root, root / gate_path, args.release)
        out = root / report_path
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text, encoding="utf-8")
        print(f"isolation: wrote {report_path}")
        return 0
    except (InputError, KeyError, TypeError, ValueError) as error:
        print(f"isolation: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
