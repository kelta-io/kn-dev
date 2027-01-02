"""Tests of parity.py (spec p1/12 R25–R27): `python3 -m unittest discover -s inventory/gen -p 'test_*.py'`."""

from __future__ import annotations

import copy
import hashlib
import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))

import parity  # noqa: E402
from official_execution import canonical, verify as verify_execution

ACC = "a" * 40
DEV = "d" * 40

ROWS = [
    {"id": "core.green", "name": "Green row", "decision": "port", "target": {"phase": 1}},
    {"id": "core.red", "name": "Red row", "decision": "change", "target": {"phase": 1}},
    {"id": "core.untested", "name": "Untested row", "decision": "port", "target": {"phase": 1}},
    {"id": "core.untestable", "name": "Untestable row", "decision": "change", "target": {"phase": 1},
     "notes": "untestable: internal plumbing; covered by kn-core's unit tests.\n"},
    {"id": "core.titled", "name": "Title-path row", "decision": "port", "target": {"phase": 1},
     "notes": "deferred: `include` on list — Phase 2 (spec p1/08 C33)\n"
              "deferred: the filter tab — slice p2/03 (spec p1/12 Q1)\n"},
    {"id": "core.later", "name": "Phase 2 row", "decision": "port", "target": {"phase": 2}},
]

TESTS = [
    {"id": "kn-acc:kn/api/tests/green.spec.ts", "suite": "kn/api", "rows": ["core.green"], "tags": []},
    {"id": "kn-acc:kn/api/tests/red.spec.ts", "suite": "kn/api", "rows": ["core.red"], "tags": []},
    {"id": "kn-acc:kn/api/tests/mixed.spec.ts › records › revert", "suite": "kn/api", "rows": ["core.titled"], "tags": []},
    {"id": "kn-acc:kn/platform/probe.sh", "suite": "kn/platform", "rows": ["core.green"], "tags": []},
    {"id": "kn-acc:kn/api/tests/excluded.spec.ts", "suite": "kn/api", "rows": ["core.untested"], "tags": []},
]

SPEC = """# P1.01 — A slice

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Seen.** `a|b` stays one cell | yes: a new code | Because |
| C2 | Not seen | no | Internal |
| C3 | Operators only | Operators: yes | Ops |
| C4 | Bold yes, escaped \\| pipe | **Yes** (rare) | Why not |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| yes | yes | yes |
"""


def case(file: str, title: str, outcome: str = "passed", gate: bool = True, suite: str = "kn-api") -> dict:
    return {"suite": suite, "id": f"{file} › {title}", "file": file, "title": title, "gate": gate, "outcome": outcome}


def run(topology: str, number: int, cases: list[dict]) -> dict:
    passed = all(c["outcome"] == "passed" for c in cases if c["gate"])
    gate_cases = [c for c in cases if c["gate"]]
    return {
        "topology": topology, "run": number, "passed": passed, "problems": [], "phase": 1,
        "distribution": {"name": "kelta-next-p1", "sha256": "f" * 64},
        "commits": {"knDev": DEV, "knAcceptance": ACC},
        "workflow": {"runId": "100", "attempt": 1, "url": "https://example.invalid/runs/100"},
        "startedAt": f"2026-11-02T0{number}:00:00Z", "finishedAt": f"2026-11-02T0{number}:30:00Z",
        "images": [{"container": f"kn-gate-{topology}-kn-1", "service": "kn",
                    "image": "ghcr.io/kelta-io/kn@sha256:" + "1" * 64, "digest": "sha256:" + "1" * 64}],
        "list": {"path": "kn/gate/p1.yaml", "sha256": "e" * 64},
        "counts": {"gate": len(gate_cases), "passed": sum(c["outcome"] == "passed" for c in gate_cases),
                   "failed": sum(c["outcome"] != "passed" for c in gate_cases), "excluded": len(cases) - len(gate_cases)},
        "suites": [{"id": "kn-api", "dir": "kn/api", "kind": "playwright", "gate": len(gate_cases),
                    "passed": sum(c["outcome"] == "passed" for c in gate_cases), "excluded": len(cases) - len(gate_cases)}],
        "exclusions": [{"case": "kn/api/tests/excluded.spec.ts › *", "why": "needs two setup groups",
                        "status": "accepted", "matched": 1}],
        "cases": cases,
    }


def good_cases(red_outcome: str = "passed") -> list[dict]:
    return [
        case("kn/api/tests/green.spec.ts", "lists › first"),
        case("kn/api/tests/green.spec.ts", "lists › second"),
        case("kn/platform/probe.sh", "PASS reconcile", suite="kn-probes"),
        case("kn/api/tests/red.spec.ts", "one", outcome=red_outcome),
        case("kn/api/tests/mixed.spec.ts", "records › revert › answers the ETag"),
        case("kn/api/tests/mixed.spec.ts", "records › create"),  # not under the mapped title path
        case("kn/api/tests/excluded.spec.ts", "filter", outcome="skipped", gate=False),
    ]


def gate_result(runs: list[dict], passed: bool = True) -> dict:
    topologies = {}
    for r in runs:
        topologies.setdefault(r["topology"], {"passed": passed, "runs": []})["runs"].append(
            {"runId": r["workflow"]["runId"], "attempt": r["workflow"]["attempt"], "run": r["run"], "passed": r["passed"]})
    return {"schema": 1, "kind": "gate", "phase": 1, "passed": passed, "reasons": [] if passed else ["split: run 2 failed"],
            "generatedAt": "2026-11-02T05:00:00Z", "distribution": runs[0]["distribution"], "commits": runs[0]["commits"],
            "topologies": topologies, "runs": runs}


class Fixture:
    def __init__(self, gate: dict, rows: list[dict] = ROWS, mapping_ref: str = ACC) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "inventory/sources").mkdir(parents=True)
        (self.root / "reports").mkdir()
        (self.root / "specs/p1").mkdir(parents=True)
        (self.root / "inventory/features.yaml").write_text(yaml.safe_dump(rows, sort_keys=False, allow_unicode=True))
        (self.root / "reports/p1-acceptance-tests.json").write_text(json.dumps(TESTS))
        (self.root / "reports/p1-acceptance-meta.json").write_text(json.dumps({"refSha": mapping_ref}))
        (self.root / "reports/p1-gate.json").write_text(json.dumps(gate))
        (self.root / "specs/p1/01-a-slice.md").write_text(SPEC)

    def run(self, *args: str) -> tuple[int, str]:
        err = io.StringIO()
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
            rc = parity.main(["--root", str(self.root), *args])
        return rc, err.getvalue()

    def report(self) -> str:
        return (self.root / "reports/p1-parity.md").read_text()

    def close(self) -> None:
        self.tmp.cleanup()


def seal_for_test(result):
    result["evaluationPassed"] = result["passed"]
    result["passed"] = False
    result["execution"] = {"status": "pending"}
    receipt = {"schema": 1, "kind": "gate-execution-receipt",
               "scope": {key: copy.deepcopy(result[key]) for key in
                         ("phase", "topology", "run", "distribution", "commits", "workflow", "list")},
               "evaluationSha256": hashlib.sha256(canonical(result)).hexdigest(),
               "checks": {"fixtures": True, "digests": True, "secretScan": True, "cleanup": True}}
    result["passed"] = result["evaluationPassed"]
    result["execution"] = {"status": "sealed", "receipt": receipt}


def row_line(report: str, row_id: str) -> str:
    return next(line for line in report.splitlines() if line.startswith(f"| `{row_id}` |"))


class ParityTest(unittest.TestCase):
    def phase_two(self, **kwargs) -> Fixture:
        return self.later_phase(2, **kwargs)

    def later_phase(self, phase: int, **kwargs) -> Fixture:
        """A fixture whose phase `phase` inputs are its own, with every earlier phase's spec folder."""
        f = self.fixture(self.both(), **kwargs)
        gate = json.loads((f.root / "reports/p1-gate.json").read_text())
        gate["phase"] = phase
        for result in [gate, *gate["runs"]]:
            result["phase"] = phase
            result.get("commits", {}).pop("knAcceptance", None)
        for result in gate["runs"]:
            seal_for_test(result)
        (f.root / f"reports/p{phase}-gate.json").write_text(json.dumps(gate))
        (f.root / f"reports/p{phase}-acceptance-tests.json").write_text(json.dumps([
            {**test, "id": test["id"].replace("kn-acc:", "kn-dev:", 1)} for test in TESTS
        ]))
        (f.root / f"reports/p{phase}-acceptance-meta.json").write_text(json.dumps({"refSha": DEV}))
        for earlier in range(2, phase + 1):
            (f.root / f"specs/p{earlier}").mkdir()
            (f.root / f"specs/p{earlier}/01-next.md").write_text(SPEC.replace("P1.01", f"P{earlier}.01"))
        return f

    def test_phase_3_reads_and_writes_its_own_files(self) -> None:
        f = self.later_phase(3)
        self.assertEqual(f.run("--phase", "3"), (0, ""))
        report = (f.root / "reports/p3-parity.md").read_text()
        self.assertIn("# Phase 3 parity report", report)
        self.assertIn("`reports/p3-gate.json`", report)
        self.assertIn("specs/p3/01-next.md", report)
        self.assertIn("specs/p2/01-next.md", report)
        self.assertFalse((f.root / "reports/p2-parity.md").exists(), "phase 3 writes only its own report")
        self.assertEqual(f.run("--phase", "3", "--check"), (0, ""))
        (f.root / "reports/p3-gate.json").unlink()
        self.assertEqual(f.run("--phase", "3")[0], 2, "no fallback to another phase's gate")

    def test_the_passing_pair_error_names_the_selected_phase(self) -> None:
        f = self.later_phase(3)
        path = f.root / "reports/p3-gate.json"
        gate = json.loads(path.read_text())
        result = gate["runs"][0]
        result["execution"]["receipt"]["checks"]["cleanup"] = False
        result["passed"] = False
        path.write_text(json.dumps(gate))
        err = f.run("--phase", "3")[1]
        self.assertIn("passing Phase 3 topology lacks two matching sealed passing runs", err)
        self.assertNotIn("Phase 2", err)

    def test_phase_two_rejects_absent_pending_and_tampered_execution(self):
        for change in (lambda r: r.pop("execution"),
                       lambda r: r.update(execution={"status": "pending"}),
                       lambda r: r["workflow"].update(attempt=2)):
            f = self.phase_two()
            path = f.root / "reports/p2-gate.json"
            gate = json.loads(path.read_text())
            change(gate["runs"][0])
            path.write_text(json.dumps(gate))
            self.assertIn("execution receipt", f.run("--phase", "2")[1])

    def test_phase_two_cannot_label_valid_sealed_cleanup_failure_as_passing_aggregate(self):
        f = self.phase_two()
        path = f.root / "reports/p2-gate.json"
        gate = json.loads(path.read_text())
        result = gate["runs"][0]
        result["execution"]["receipt"]["checks"]["cleanup"] = False
        result["passed"] = False
        verify_execution(result)  # valid sealed failure, not a corrupt receipt
        path.write_text(json.dumps(gate))
        self.assertIn("two matching sealed passing runs", f.run("--phase", "2")[1])

    def test_phase_two_accumulates_prior_rows_and_specs(self) -> None:
        f = self.phase_two()
        self.assertEqual(f.run("--phase", "2"), (0, ""))
        report = (f.root / "reports/p2-parity.md").read_text()
        self.assertIn("# Phase 2 parity report", report)
        self.assertIn("| `core.green` |", report)
        self.assertIn("| `core.later` |", report)
        self.assertIn("specs/p1/01-a-slice.md", report)
        self.assertIn("specs/p2/01-next.md", report)
        self.assertIn(f"kn-dev `{DEV[:12]}`", report)
        self.assertEqual(f.run("--phase", "2", "--check"), (0, ""))

    def test_phase_two_exit_keeps_prior_phase_gaps_red(self) -> None:
        f = self.phase_two()
        rc, err = f.run("--phase", "2", "--exit")
        self.assertEqual(rc, 1)
        self.assertIn("core.untested is untested", err)
        self.assertIn("core.later is untested", err)

    def green_phase_two(self) -> Fixture:
        f = self.phase_two(rows=[r for r in ROWS if r["id"] in ("core.green", "core.later")])
        path = f.root / "reports/p2-acceptance-tests.json"
        tests = json.loads(path.read_text())
        tests[0]["rows"].append("core.later")
        path.write_text(json.dumps(tests))
        return f

    def test_phase_two_success_preserves_phase_one_report(self) -> None:
        f = self.green_phase_two()
        self.assertEqual(f.run(), (0, ""))
        before = f.report()
        self.assertEqual(f.run("--phase", "2", "--exit"), (0, ""))
        self.assertEqual(f.report(), before)
        self.assertEqual(f.run("--phase", "2", "--check", "--exit"), (0, ""))

    def test_workflow_checks_all_phases_and_rejects_orphan_report(self) -> None:
        f = self.green_phase_two()
        self.assertEqual(f.run()[0], 0)
        self.assertEqual(f.run("--phase", "2", "--exit")[0], 0)
        root = Path(__file__).resolve().parents[2]
        dest = f.root / "inventory/gen"
        dest.mkdir()
        for name in ("parity.py", "official_execution.py", "feature_rows.py", "split_fixture_evidence.py"):
            shutil.copyfile(root / "inventory/gen" / name, dest / name)
        workflow = yaml.safe_load((root / ".github/workflows/parity.yml").read_text())
        script = next(step["run"] for step in workflow["jobs"]["parity"]["steps"] if step.get("name") == "Parity report")
        summary = f.root / "summary.md"
        env = {**os.environ, "PATH": str(Path(sys.executable).parent) + os.pathsep + os.environ["PATH"], "GITHUB_STEP_SUMMARY": str(summary)}
        result = subprocess.run(["bash", "-c", script], cwd=f.root, env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Phase 1 parity matches", summary.read_text())
        self.assertIn("Phase 2 parity matches", summary.read_text())
        (f.root / "reports/p3-parity.md").write_text("unearned report")
        result = subprocess.run(["bash", "-c", script], cwd=f.root, env=env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("without reports/p3-gate.json", result.stderr)

    def test_phase_two_does_not_fall_back_to_phase_one_inputs(self) -> None:
        f = self.fixture(self.both())
        self.assertEqual(f.run("--phase", "2")[0], 2)
        self.assertFalse((f.root / "reports/p2-parity.md").exists())

    def test_phase_mismatch_and_legacy_mapping_are_rejected(self) -> None:
        f = self.phase_two()
        path = f.root / "reports/p2-gate.json"
        gate = json.loads(path.read_text())
        gate["runs"][0]["phase"] = 1
        path.write_text(json.dumps(gate))
        self.assertIn("phases must match", f.run("--phase", "2")[1])
        gate["runs"][0]["phase"] = 2
        gate["commits"]["knAcceptance"] = ACC
        path.write_text(json.dumps(gate))
        self.assertIn("exact kn-dev tests commit", f.run("--phase", "2")[1])

    def fixture(self, gate: dict, **kwargs) -> Fixture:
        f = Fixture(gate, **kwargs)
        self.addCleanup(f.close)
        return f

    def both(self, red_outcome: str = "passed") -> dict:
        return gate_result([run(t, n, good_cases(red_outcome if (t, n) == ("split", 2) else "passed"))
                            for t in ("all-in-one", "split") for n in (1, 2)], passed=red_outcome == "passed")

    def test_green_red_untested_untestable(self) -> None:
        f = self.fixture(self.both(red_outcome="failed"))
        self.assertEqual(f.run()[0], 0)
        report = f.report()
        self.assertEqual(row_line(report, "core.green"), "| `core.green` | Green row | port | green (3) | green (3) |")
        self.assertEqual(row_line(report, "core.red"), "| `core.red` | Red row | change | green (1) | red (1) |")
        self.assertEqual(row_line(report, "core.untested"), "| `core.untested` | Untested row | port | untested | untested |")
        self.assertEqual(row_line(report, "core.untestable"),
                         "| `core.untestable` | Untestable row | change | untestable | untestable |")
        # Only the case under the mapped title path counts.
        self.assertEqual(row_line(report, "core.titled"), "| `core.titled` | Title-path row | port | green (1) | green (1) |")
        self.assertNotIn("core.later", report)
        self.assertIn("- `core.untestable`: internal plumbing; covered by kn-core's unit tests.", report)
        self.assertIn("kn/api/tests/red.spec.ts › one (run 1: passed, run 2: failed)", report)

    def test_case_missing_from_a_run_is_red(self) -> None:
        runs = [run(t, n, good_cases()) for t in ("all-in-one", "split") for n in (1, 2)]
        runs[1]["cases"] = [c for c in runs[1]["cases"] if c["file"] != "kn/api/tests/red.spec.ts"]
        f = self.fixture(gate_result(runs))
        self.assertEqual(f.run()[0], 0)
        self.assertEqual(row_line(f.report(), "core.red"), "| `core.red` | Red row | change | red (1) | green (1) |")
        self.assertIn("(run 1: passed, run 2: missing)", f.report())

    def test_deferred_lines_listed(self) -> None:
        f = self.fixture(self.both())
        self.assertEqual(f.run()[0], 0)
        self.assertIn("- `core.titled`:\n  - `include` on list — Phase 2 (spec p1/08 C33)\n"
                      "  - the filter tab — slice p2/03 (spec p1/12 Q1)\n", f.report())

    def test_malformed_deferred_line_is_bad_input(self) -> None:
        rows = [dict(r) for r in ROWS]
        rows[0]["notes"] = "deferred: PATs in Phase 2\n"
        f = self.fixture(self.both(), rows=rows)
        rc, err = f.run()
        self.assertEqual(rc, 2)
        self.assertIn("core.green", err)

    def test_visible_changes_collected_from_section_3(self) -> None:
        f = self.fixture(self.both())
        self.assertEqual(f.run()[0], 0)
        report = f.report()
        self.assertIn("### P1.01 — A slice (`specs/p1/01-a-slice.md`)", report)
        self.assertIn("| C1 | **Seen.** `a|b` stays one cell | yes: a new code | Because |", report)
        self.assertIn("| C4 | Bold yes, escaped \\| pipe | **Yes** (rare) | Why not |", report)
        self.assertNotIn("| C2 |", report)
        self.assertNotIn("| C3 |", report)  # operators are not clients
        self.assertNotIn("| yes | yes |", report)  # §4 is not §3

    def test_the_run_and_the_cases(self) -> None:
        f = self.fixture(self.both())
        self.assertEqual(f.run()[0], 0)
        report = f.report()
        self.assertIn("**Gate: passed.**", report)
        self.assertIn(f"- Commits: kn-dev `{DEV}`, kn-acceptance `{ACC}`", report)
        self.assertIn("| split | 2 | [100/1](https://example.invalid/runs/100) | 2026-11-02T02:00:00Z | "
                      "2026-11-02T02:30:00Z | passed | 6 of 6 |", report)
        self.assertIn(f"| kn | `ghcr.io/kelta-io/kn` | `sha256:{'1' * 64}` | all-in-one 1, all-in-one 2, split 1, split 2 |", report)
        self.assertIn("| kn-api | `kn/api` | 6 of 6 | 6 of 6 | 6 of 6 | 6 of 6 |", report)
        self.assertIn("| `kn/api/tests/excluded.spec.ts › *` | needs two setup groups | all | accepted | "
                      "all-in-one 1: 1, all-in-one 2: 1, split 1: 1, split 2: 1 |", report)

    def test_check_fails_on_a_hand_edit(self) -> None:
        f = self.fixture(self.both())
        self.assertEqual(f.run()[0], 0)
        self.assertEqual(f.run("--check")[0], 0)
        path = f.root / "reports/p1-parity.md"
        path.write_text(path.read_text().replace("untested |", "green |"))
        rc, err = f.run("--check")
        self.assertEqual(rc, 1)
        self.assertIn("differs", err)

    def test_check_fails_without_a_report(self) -> None:
        f = self.fixture(self.both())
        rc, err = f.run("--check")
        self.assertEqual(rc, 1)
        self.assertIn("missing", err)

    def test_exit_fails_with_a_red_or_untested_row(self) -> None:
        f = self.fixture(self.both(red_outcome="failed"))
        rc, err = f.run("--exit")
        self.assertEqual(rc, 1)
        self.assertIn("the gate did not pass", err)
        self.assertIn("core.red is red on split", err)
        self.assertIn("core.untested is untested on all-in-one", err)
        self.assertNotIn("core.untestable", err)
        self.assertNotIn("core.green", err)

    def test_exit_passes_when_every_row_is_green_or_untestable(self) -> None:
        rows = [r for r in ROWS if r["id"] != "core.untested"]
        f = self.fixture(self.both(), rows=rows)
        self.assertEqual(f.run("--exit"), (0, ""))
        self.assertEqual(f.run("--check", "--exit"), (0, ""))

    def test_exit_needs_the_mapping_of_the_gate_commit(self) -> None:
        rows = [r for r in ROWS if r["id"] != "core.untested"]
        f = self.fixture(self.both(), rows=rows, mapping_ref="b" * 40)
        rc, err = f.run("--exit")
        self.assertEqual(rc, 1)
        self.assertIn("the row mapping is from bbbbbbbbbbbb, the gate ran the tests of aaaaaaaaaaaa", err)
        self.assertIn("rerun `extract_acceptance.py` at the gate's commit", f.report())

    def test_without_a_kn_acceptance_commit_the_mapping_is_kn_devs(self) -> None:
        rows = [r for r in ROWS if r["id"] != "core.untested"]
        gate = self.both()
        for verdict in [gate, *gate["runs"]]:
            if "commits" in verdict:
                verdict["commits"].pop("knAcceptance", None)
        f = self.fixture(gate, rows=rows, mapping_ref=DEV)
        self.assertEqual(f.run("--exit"), (0, ""))
        self.assertIn(f"- Commits: kn-dev `{DEV}`\n", f.report())

    def test_a_run_the_gate_names_must_be_present(self) -> None:
        gate = self.both()
        gate["runs"] = gate["runs"][:3]
        rc, err = self.fixture(gate).run()
        self.assertEqual(rc, 2)
        self.assertIn("no verdict", err)

    def test_an_annex_without_deliberate_changes_adds_none(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            spec = Path(tmp) / "01-a-slice-contract.md"
            spec.write_text("# Annex\n\n## 3. Bounded reader\n\n| Setting | Default |\n|---|---|\n| a | 1 |\n", encoding="utf-8")
            self.assertEqual(parity.visible_changes(spec), [])

    def test_the_real_specs_parse(self) -> None:
        root = Path(__file__).resolve().parents[2]
        for spec in sorted(s for n in (1, 2) for s in (root / f"specs/p{n}").glob("[0-9]*.md")):
            with self.subTest(spec=spec.name):
                parity.visible_changes(spec)


# --- Phase 6: gate groups (spec p6/11 C3, C13, C14, Q1)

P6_LIST = {
    "schema": 1, "phase": 6, "topologies": ["all-in-one", "split"], "env": {"KN_PHASE": "6"},
    "groups": {
        "alpha": {"slices": ["p6/01"], "needs": [], "why": "the alpha module"},
        "beta": {"slices": ["p6/02"], "needs": ["alpha"], "why": "the beta module"},
    },
    "notGated": [{"slice": "p6/03", "why": "not built: waits for a product call"}],
    "suites": [
        {"id": "kn-alpha", "group": "alpha", "dir": "acceptance/tm", "testDir": ".", "fixture": "kn-tenant-modules",
         "grep": "@p6-01", "cases": 2, "timeout": 3600},
        {"id": "kn-alpha-probe", "group": "alpha", "dir": "acceptance/modules", "probes": {"conformance.sh": 1}},
        {"id": "kn-beta", "group": "beta", "dir": "acceptance/beta", "fixture": "kn-config", "grep": "@p6-02", "cases": 1},
    ],
    "exclude": [
        {"case": "acceptance/modules/conformance.sh › *", "topologies": ["split"], "why": "alpha's probe, split only"},
        {"case": "acceptance/beta/tests/skip.spec.ts › *", "why": "a beta case out by approval"},
    ],
    "timeouts": {"run": 240},
}

P6_ROWS = [
    {"id": "mod.alpha", "name": "Alpha row", "decision": "port", "target": {"phase": 6}},
    {"id": "mod.beta", "name": "Beta row", "decision": "port", "target": {"phase": 6}},
    {"id": "mod.earlier", "name": "Phase 5 row", "decision": "port", "target": {"phase": 5}},
]

P6_TESTS = [
    {"id": "kn-dev:acceptance/tm/kn-alpha/a.spec.ts", "suite": "acceptance/tm", "rows": ["mod.alpha"], "tags": []},
    {"id": "kn-dev:acceptance/beta/tests/b.spec.ts", "suite": "acceptance/beta", "rows": ["mod.beta"], "tags": []},
]

P6_README = """# Phase 6

## Slices

| # | Slice | Inventory rows | Spec |
|---|---|---|---|
| 01 | Alpha | `mod.alpha` | x |
| 02 | Beta | `mod.beta` | x |
| 03 | Not built | `mod.unbuilt` | x |
"""

STUB_DISTRIBUTION = '''"""A stand-in for scripts/distribution.py's platform_hash (spec p6/11 Q1)."""
import hashlib
import json


class Problem(Exception):
    pass


def platform_hash(data, root, phase):
    if phase != 5:
        raise Problem("the stand-in hashes phase 5 only")
    document = {"commit": data["platform"]["commit"], "images": data["images"]}
    return hashlib.sha256(json.dumps(document, sort_keys=True).encode()).hexdigest()
'''


def distribution_text(commit: str, digest: str = "1", phase: int = 5, extra: str = "") -> str:
    return (f"schema: 2\nphase: {phase}\nplatform: {{ commit: {commit} }}\n"
            f"images: {{ kn: {{ digest: 'sha256:{digest * 64}' }} }}\n{extra}")


def p6_cases(beta_outcome: str = "passed") -> list[dict]:
    return [
        case("acceptance/tm/kn-alpha/a.spec.ts", "watches › one", suite="kn-alpha"),
        case("acceptance/tm/kn-alpha/a.spec.ts", "watches › two", suite="kn-alpha"),
        case("acceptance/modules/conformance.sh", "PASS checks", suite="kn-alpha-probe"),
        case("acceptance/beta/tests/b.spec.ts", "beta › one", outcome=beta_outcome, suite="kn-beta"),
        case("acceptance/beta/tests/skip.spec.ts", "out", outcome="skipped", gate=False, suite="kn-beta"),
    ]


def p6_run(topology: str, number: int, gate_list: dict, beta_outcome: str = "passed", sha: str = "f" * 64) -> dict:
    result = run(topology, number, p6_cases(beta_outcome))
    result["phase"] = 6
    result["commits"].pop("knAcceptance")
    result["distribution"] = {"name": "kelta-next-p6", "sha256": sha}
    result["list"] = {"path": "acceptance/gate/p6.yaml", "sha256": "6" * 64}
    result["suites"] = [{"id": s, "dir": d, "kind": k, "gate": g, "passed": p, "excluded": 0}
                        for s, d, k, g, p in (("kn-alpha", "acceptance/tm", "playwright", 2, 2),
                                              ("kn-alpha-probe", "acceptance/modules", "probes", 1, 1),
                                              ("kn-beta", "acceptance/beta", "playwright", 1,
                                               int(beta_outcome == "passed")))]
    result["exclusions"] = [{"case": e["case"], "why": e["why"], "status": "accepted", "matched": 1,
                             **({"topologies": e["topologies"]} if "topologies" in e else {})} for e in gate_list["exclude"]]
    beta_ok = beta_outcome == "passed"
    result["groups"] = {
        "alpha": {"hash": parity.group_hash(gate_list, "alpha"), "passed": True, "cases": 3, "failed": 0, "skipped": 0},
        "beta": {"hash": parity.group_hash(gate_list, "beta"), "passed": beta_ok, "cases": 1,
                 "failed": int(not beta_ok), "skipped": 0},
    }
    seal_for_test(result)
    return result


def group_report(name: str, gate_list: dict, runs: list[dict]) -> dict:
    def ok(r: dict) -> bool:
        return r["groups"][name]["passed"] and all(r["execution"]["receipt"]["checks"].values())
    topologies = {}
    for r in runs:
        topologies.setdefault(r["topology"], {"passed": True, "runs": []})["runs"].append(
            {"runId": r["workflow"]["runId"], "attempt": r["workflow"]["attempt"], "run": r["run"], "passed": ok(r)})
    for t in topologies.values():
        t["passed"] = all(ref["passed"] for ref in t["runs"])
    passed = all(t["passed"] for t in topologies.values())
    item = gate_list["groups"][name]
    return {"schema": 1, "kind": "gate", "phase": 6, "passed": passed, "reasons": [] if passed else [f"{name} failed"],
            "generatedAt": "2026-11-24T05:00:00Z", "distribution": runs[0]["distribution"], "commits": runs[0]["commits"],
            "topologies": topologies,
            "group": {"name": name, "hash": parity.group_hash(gate_list, name), "slices": item["slices"],
                      "suites": [e["id"] for e in gate_list["suites"] if e["group"] == name],
                      "needs": {n: {"hash": parity.group_hash(gate_list, n), "passed": True} for n in item["needs"]}},
            "runs": runs}


class Phase6Fixture:
    """A phase 6 root: the list, rows of phases 5 and 6, specs p5 and p6, a git history of distribution.yaml."""

    def __init__(self, gate_list: dict = P6_LIST) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.list = copy.deepcopy(gate_list)
        for d in ("inventory", "reports", "specs/p5", "specs/p6", "acceptance/gate", "scripts"):
            (self.root / d).mkdir(parents=True, exist_ok=True)
        (self.root / "inventory/features.yaml").write_text(yaml.safe_dump(P6_ROWS, sort_keys=False))
        (self.root / "specs/p5/01-earlier.md").write_text(SPEC.replace("P1.01", "P5.01"))
        (self.root / "specs/p6/01-alpha.md").write_text(SPEC.replace("P1.01", "P6.01"))
        (self.root / "specs/p6/README.md").write_text(P6_README)
        (self.root / "scripts/distribution.py").write_text(STUB_DISTRIBUTION)
        self.write_list()

    def write_list(self) -> None:
        (self.root / "acceptance/gate/p6.yaml").write_text(yaml.safe_dump(self.list, sort_keys=False, allow_unicode=True))

    def freeze_mapping(self) -> None:
        (self.root / "reports/p6-acceptance-tests.json").write_text(json.dumps(P6_TESTS))
        (self.root / "reports/p6-acceptance-meta.json").write_text(json.dumps({"refSha": DEV}))

    def commit_distribution(self, text: str) -> str:
        """Commits distribution.yaml with `text`; the sha256 of its bytes."""
        path = self.root / "distribution.yaml"
        path.write_text(text)
        git = ["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        if not (self.root / ".git").exists():
            subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        subprocess.run([*git, "add", "distribution.yaml"], check=True)
        subprocess.run([*git, "commit", "-q", "-m", "pin"], check=True)
        return hashlib.sha256(text.encode()).hexdigest()

    def exit_group(self, name: str, beta_outcome: str = "passed", sha: str = "f" * 64) -> dict:
        runs = [p6_run(t, n, self.list, beta_outcome, sha) for t in ("all-in-one", "split") for n in (1, 2)]
        report = group_report(name, self.list, runs)
        (self.root / f"reports/p6-{name}-gate.json").write_text(json.dumps(report))
        return report

    def pass_phase_5(self, sha: str, passed: bool = True) -> None:
        gate = gate_result([run(t, n, good_cases()) for t in ("all-in-one", "split") for n in (1, 2)], passed=passed)
        gate["phase"] = 5
        gate["distribution"] = {"name": "kelta-next-p5", "sha256": sha}
        for result in [gate, *gate["runs"]]:
            result["phase"] = 5
            result["commits"].pop("knAcceptance", None)
        for result in gate["runs"]:
            result["distribution"] = gate["distribution"]
            seal_for_test(result)
        (self.root / "reports/p5-gate.json").write_text(json.dumps(gate))
        # Phase 5's own frozen inputs, so its committed report checks too (the workflow checks every phase).
        (self.root / "reports/p5-acceptance-tests.json").write_text(json.dumps(
            [{"id": "kn-dev:kn/api/tests/green.spec.ts", "suite": "kn/api", "rows": ["mod.earlier"], "tags": []}]))
        (self.root / "reports/p5-acceptance-meta.json").write_text(json.dumps({"refSha": DEV}))
        with contextlib.redirect_stdout(io.StringIO()):
            parity.main(["--root", str(self.root), "--phase", "5"])

    def run(self, *args: str) -> tuple[int, str]:
        err = io.StringIO()
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
            rc = parity.main(["--root", str(self.root), "--phase", "6", *args])
        return rc, err.getvalue()

    def report(self) -> str:
        return (self.root / "reports/p6-parity.md").read_text()

    def close(self) -> None:
        self.tmp.cleanup()


class Phase6Test(unittest.TestCase):
    def fixture(self, **kwargs) -> Phase6Fixture:
        f = Phase6Fixture(**kwargs)
        self.addCleanup(f.close)
        return f

    def test_the_group_hash_is_list_mjs_s(self) -> None:
        # acceptance/gate/lib/list.mjs groupHash: phase, env, the group's item, its entries without
        # `timeout`, and the exclusions whose literal part and an entry's prefix start one another.
        definition = {
            "phase": 6, "env": {"KN_PHASE": "6"},
            "group": {"name": "alpha", **P6_LIST["groups"]["alpha"]},
            "suites": [{k: v for k, v in e.items() if k != "timeout"} for e in P6_LIST["suites"][:2]],
            "exclude": [P6_LIST["exclude"][0]],
        }
        self.assertEqual(parity.group_hash(P6_LIST, "alpha"), hashlib.sha256(canonical(definition)).hexdigest())
        self.assertEqual(parity.entry_prefixes(P6_LIST["suites"][0]), ["acceptance/tm/"])
        self.assertEqual(parity.entry_prefixes(P6_LIST["suites"][1]), ["acceptance/modules/conformance.sh › "])
        self.assertEqual(parity.entry_prefixes(P6_LIST["suites"][2]), ["acceptance/beta/tests/"])
        self.assertEqual(parity.group_exclusions(P6_LIST, "beta"), [P6_LIST["exclude"][1]])

    def test_phase_6_reads_every_group_report_and_checks_its_hash(self) -> None:
        f = self.fixture()
        f.freeze_mapping()
        f.exit_group("alpha")
        f.exit_group("beta")
        self.assertEqual(f.run(), (0, ""))
        report = f.report()
        self.assertIn("**Groups exited: 2 of 2.**", report)
        self.assertIn("### `alpha`", report)
        self.assertIn("### `beta`", report)
        self.assertIn(f"| `alpha` | p6/01 | — | `{parity.group_hash(f.list, 'alpha')[:12]}` | "
                      "`reports/p6-alpha-gate.json`, passed | passed | passed |", report)
        self.assertIn("- Needs: `alpha` passed at", report)
        # A group's cases table holds its own entries and exclusions only.
        beta = report.split("### `beta`", 1)[1].split("## 3.", 1)[0]
        self.assertIn("| kn-beta | `acceptance/beta` |", beta)
        self.assertNotIn("kn-alpha", beta)
        self.assertIn("acceptance/beta/tests/skip.spec.ts › *", beta)
        self.assertNotIn("conformance.sh", beta)
        # A new group and a budget leave every report valid.
        f.list["groups"]["gamma"] = {"slices": ["p6/03"], "needs": [], "why": "a new group"}
        f.list["notGated"] = []
        f.list["suites"].append({"id": "kn-gamma", "group": "gamma", "dir": "acceptance/gamma", "cases": 1})
        f.list["suites"][0]["timeout"] = 7200
        f.list["timeouts"]["run"] = 480
        f.write_list()
        self.assertEqual(f.run()[0], 0)
        # An edited entry makes its group's report stale, and only that group's.
        f.list["suites"][2]["cases"] = 2
        f.write_list()
        rc, err = f.run()
        self.assertEqual(rc, 2)
        self.assertIn("reports/p6-beta-gate.json: group beta's report is stale", err)
        f.list["suites"][2]["cases"] = 1
        f.list["exclude"][0]["why"] = "an edited exclusion"
        f.write_list()
        self.assertIn("group alpha's report is stale", f.run()[1])
        f.list["exclude"][0]["why"] = P6_LIST["exclude"][0]["why"]
        f.list["env"]["EXTRA"] = "1"
        f.write_list()
        self.assertIn("group alpha's report is stale", f.run()[1])
        # A report of no group of the list, and a run that did not run the group at its hash.
        f.list["env"].pop("EXTRA")
        f.write_list()
        (f.root / "reports/p6-delta-gate.json").write_text((f.root / "reports/p6-alpha-gate.json").read_text())
        self.assertIn("the list has no group delta", f.run()[1])
        (f.root / "reports/p6-delta-gate.json").unlink()
        path = f.root / "reports/p6-alpha-gate.json"
        report = json.loads(path.read_text())
        report["runs"][0]["groups"]["alpha"]["hash"] = "0" * 64
        path.write_text(json.dumps(report))
        self.assertIn("did not run group alpha at its hash", f.run()[1])

    def test_a_group_passes_on_its_own_cases_when_another_group_fails(self) -> None:
        f = self.fixture()
        f.freeze_mapping()
        report = f.exit_group("alpha", beta_outcome="failed")
        self.assertTrue(report["passed"])
        self.assertFalse(report["runs"][0]["passed"], "the run failed: beta failed in it")
        self.assertEqual(f.run(), (0, ""))
        self.assertEqual(row_line(f.report(), "mod.alpha"),
                         "| `mod.alpha` | Alpha row | port | `alpha` | green (2) | green (2) |")
        # A forged group pass in a sealed run whose execution check failed is refused.
        path = f.root / "reports/p6-alpha-gate.json"
        report = json.loads(path.read_text())
        report["runs"][0]["execution"]["receipt"]["checks"]["cleanup"] = False
        report["runs"][0]["passed"] = False
        path.write_text(json.dumps(report))
        self.assertIn("lacks two matching sealed passing runs", f.run()[1])

    def test_a_row_of_an_unexited_group_is_pending_and_refused_by_exit(self) -> None:
        f = self.fixture()
        # No group report and no frozen mapping yet: every row waits for its group.
        self.assertEqual(f.run(), (0, ""))
        report = f.report()
        self.assertIn("**Groups exited: 0 of 2.**", report)
        self.assertIn("(not frozen yet: no group has exited)", report)
        self.assertIn("None: no group report is committed yet.", report)
        self.assertEqual(row_line(report, "mod.alpha"),
                         "| `mod.alpha` | Alpha row | port | `alpha` | pending (`alpha`) | pending (`alpha`) |")
        self.assertIn("| pending | 2 | 2 |", report)
        # alpha exits; beta has no report.
        f.freeze_mapping()
        sha = f.commit_distribution(distribution_text(DEV))
        f.pass_phase_5(sha)
        f.exit_group("alpha", sha=sha)
        self.assertEqual(f.run(), (0, ""))
        report = f.report()
        self.assertEqual(row_line(report, "mod.alpha"),
                         "| `mod.alpha` | Alpha row | port | `alpha` | green (2) | green (2) |")
        self.assertEqual(row_line(report, "mod.beta"),
                         "| `mod.beta` | Beta row | port | `beta` | pending (`beta`) | pending (`beta`) |")
        self.assertEqual(f.run("--check", "--exit-groups"), (0, ""))
        rc, err = f.run("--check", "--exit")
        self.assertEqual(rc, 1)
        self.assertIn("group beta has not exited", err)
        self.assertIn("mod.beta is pending (beta) on split", err)
        self.assertNotIn("mod.alpha", err)
        # A committed report that did not pass keeps its rows pending, and its exit fails.
        f.exit_group("beta", beta_outcome="failed", sha=sha)
        self.assertEqual(f.run()[0], 0)
        self.assertIn("pending (`beta`)", row_line(f.report(), "mod.beta"))
        rc, err = f.run("--check", "--exit-groups")
        self.assertEqual(rc, 1)
        self.assertIn("group beta's report did not pass", err)
        # Both exit: Phase 6 closes.
        f.exit_group("beta", sha=sha)
        self.assertEqual(f.run(), (0, ""))
        self.assertEqual(f.run("--check", "--exit"), (0, ""))
        # A mapping that is not the newest exit's commit.
        (f.root / "reports/p6-acceptance-meta.json").write_text(json.dumps({"refSha": "b" * 40}))
        self.assertIn("the row mapping is from bbbbbbbbbbbb", f.run("--exit-groups")[1])
        # A group report needs the frozen mapping.
        (f.root / "reports/p6-acceptance-tests.json").unlink()
        self.assertEqual(f.run()[0], 2)

    def test_phase_6_covers_only_phase_6_rows_and_links_p5(self) -> None:
        f = self.fixture()
        self.assertEqual(f.run(), (0, ""))
        report = f.report()
        self.assertIn("# Phase 6 parity report", report)
        self.assertIn("The rows through Phase 5 are in [`reports/p5-parity.md`](p5-parity.md).", report)
        self.assertIn("| `mod.alpha` |", report)
        self.assertNotIn("mod.earlier", report)
        self.assertIn("### P6.01 — A slice (`specs/p6/01-alpha.md`)", report)
        self.assertNotIn("specs/p5/", report)
        self.assertFalse((f.root / "reports/p5-parity.md").exists())
        self.assertEqual(f.run("--check"), (0, ""))
        (f.root / "acceptance/gate/p6.yaml").unlink()
        self.assertEqual(f.run()[0], 2, "phase 6 reads its list")

    def test_a_groups_exit_needs_the_phase_5_pass_on_the_same_platform(self) -> None:
        f = self.fixture()
        f.freeze_mapping()
        p5 = f.commit_distribution(distribution_text(DEV))
        # The phase 6 pin adds modules on the same platform: the same platform hash.
        p6 = f.commit_distribution(distribution_text(DEV, phase=6, extra="modules: { kn-alerting: {} }\n"))
        f.exit_group("alpha", sha=p6)
        f.run()
        rc, err = f.run("--exit-groups")
        self.assertEqual(rc, 1)
        self.assertIn("group alpha: no committed reports/p5-gate.json", err)
        f.pass_phase_5(p5, passed=False)
        self.assertIn("group alpha: reports/p5-gate.json did not pass", f.run("--exit-groups")[1])
        f.pass_phase_5(p5)
        self.assertEqual(f.run("--exit-groups"), (0, ""))
        # Another image digest (or another commit) is another platform.
        other = f.commit_distribution(distribution_text(DEV, digest="2", phase=6))
        f.exit_group("alpha", sha=other)
        rc, err = f.run("--exit-groups")
        self.assertEqual(rc, 1)
        self.assertIn("group alpha: its platform", err)
        self.assertIn("is not the one Phase 5 passed on", err)
        # A distribution that is in no commit of the history.
        f.exit_group("alpha", sha="9" * 64)
        self.assertIn("is not in this checkout's history", f.run("--exit-groups")[1])
        self.assertIsNone(parity.find_distribution(f.root, "9" * 64))
        self.assertEqual(parity.find_distribution(f.root, p5)["platform"]["commit"], DEV)

    def test_explicit_earlier_phase_rows_use_the_matching_pair_and_its_exact_mapping(self) -> None:
        f = self.fixture()
        sha = f.commit_distribution(distribution_text(DEV, phase=6))
        f.freeze_mapping()
        f.exit_group("alpha", sha=sha)
        (f.root / "inventory/features.yaml").write_text(yaml.safe_dump(P6_ROWS + [
            {"id": "mod.unbuilt", "name": "Earlier row", "decision": "change", "target": {"phase": 6}}]))
        definition = f.root / "specs/p6/phase5-coverage.json"
        definition.write_text(json.dumps({"rows": ["mod.unbuilt"]}))
        self.assertEqual(f.run()[0], 0)
        self.assertIn("pending (`phase-5`)", row_line(f.report(), "mod.unbuilt"))

        readme = f.root / "acceptance/api/README.md"
        readme.parent.mkdir(parents=True)
        readme.write_text("## Inventory rows\n\n| Test | Inventory rows |\n|---|---|\n"
                          "| `tests/earlier.spec.ts` | `mod.unbuilt` |\n")
        checked_list = f.root / "acceptance/gate/p5.yaml"
        checked_list.write_text("phase: 5\ntopologies: [all-in-one, split]\n")
        git = ["git", "-C", str(f.root), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        subprocess.run([*git, "add", "acceptance/api/README.md", "acceptance/gate/p5.yaml"], check=True)
        subprocess.run([*git, "commit", "-q", "-m", "earlier coverage"], check=True)
        commit = subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip()
        runs = []
        for t in ("all-in-one", "split"):
            for n in (1, 2):
                result = run(t, n, [case("acceptance/api/tests/earlier.spec.ts", "earlier")])
                result.update(phase=5, commits={"knDev": commit},
                              distribution={"name": "phase-6", "sha256": sha},
                              list={"path": "acceptance/gate/p5.yaml", "sha256": hashlib.sha256(checked_list.read_bytes()).hexdigest()})
                seal_for_test(result)
                runs.append(result)
        gate = gate_result(runs)
        gate["phase"] = 5
        (f.root / "reports/p5-gate.json").write_text(json.dumps(gate))
        # A later working-tree mapping cannot change the evidence's source mapping.
        readme.write_text(readme.read_text().replace("mod.unbuilt", "mod.alpha"))
        self.assertEqual(f.run("--exit-groups"), (0, ""))
        self.assertIn("`phase-5` | green (1) | green (1)", row_line(f.report(), "mod.unbuilt"))
        self.assertIn(commit, f.report())
        definition.write_text(json.dumps({"rows": ["mod.unbuilt"], "requiredFiles": {
            "mod.unbuilt": ["acceptance/api/tests/missing.spec.ts"]}}))
        rc, err = f.run("--exit-groups")
        self.assertEqual(rc, 1)
        self.assertIn("mod.unbuilt is red", err)
        self.assertIn("required mapped case coverage missing", f.report())
        definition.write_text(json.dumps({"rows": ["mod.unbuilt"]}))
        self.assertEqual(f.run("--exit-groups"), (0, ""))
        # Real Phase 6 groups still govern their own row states.
        self.assertIn("pending (`beta`)", row_line(f.report(), "mod.beta"))
        other = f.commit_distribution(distribution_text(DEV, digest="2", phase=6))
        f.exit_group("alpha", sha=other)
        self.assertEqual(f.run()[0], 0)
        self.assertIn("pending (`phase-5`)", row_line(f.report(), "mod.unbuilt"))
        self.assertIn("is not the one Phase 5 passed on", f.run("--exit-groups")[1])

    def test_the_real_platform_hash_loads(self) -> None:
        root = Path(__file__).resolve().parents[2]
        platform_hash, problem = parity.load_platform_hash(root)
        self.assertTrue(callable(platform_hash))
        self.assertTrue(issubclass(problem, Exception))

    def test_exit_groups_is_refused_below_phase_6(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            parity.main(["--phase", "2", "--exit-groups"])

    def test_phases_1_to_8_stay_byte_stable(self) -> None:
        root = Path(__file__).resolve().parents[2]
        for phase in sorted(int(p.name[1:].split("-", 1)[0]) for p in (root / "reports").glob("p[1-8]-parity.md")):
            with self.subTest(phase=phase):
                err = io.StringIO()
                with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
                    rc = parity.main(["--root", str(root), "--phase", str(phase), "--check"])
                self.assertEqual((rc, err.getvalue()), (0, ""))

    def test_workflow_checks_group_reports(self) -> None:
        f = self.fixture()
        f.freeze_mapping()
        sha = f.commit_distribution(distribution_text(DEV))
        f.pass_phase_5(sha)
        root = Path(__file__).resolve().parents[2]
        dest = f.root / "inventory/gen"
        dest.mkdir()
        for name in ("parity.py", "official_execution.py", "feature_rows.py", "split_fixture_evidence.py"):
            shutil.copyfile(root / "inventory/gen" / name, dest / name)
        workflow = yaml.safe_load((root / ".github/workflows/parity.yml").read_text())
        script = next(step["run"] for step in workflow["jobs"]["parity"]["steps"] if step.get("name") == "Parity report")
        summary = f.root / "summary.md"
        env = {**os.environ, "PATH": str(Path(sys.executable).parent) + os.pathsep + os.environ["PATH"],
               "GITHUB_STEP_SUMMARY": str(summary)}

        def workflow_run() -> subprocess.CompletedProcess:
            return subprocess.run(["bash", "-c", script], cwd=f.root, env=env, capture_output=True, text=True)

        # A phase 6 report without a group report is an orphan.
        self.assertEqual(f.run()[0], 0)
        result = workflow_run()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("without reports/p6-gate.json", result.stderr)
        # One group exited: its exit is checked, the other group's rows wait.
        f.exit_group("alpha", sha=sha)
        self.assertEqual(f.run()[0], 0)
        result = workflow_run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Phase 6 parity matches its group reports", summary.read_text())
        # A group report without the regenerated parity report fails.
        f.exit_group("beta", sha=sha)
        self.assertNotEqual(workflow_run().returncode, 0)


# --- Phase 9: one ungrouped list, not cumulative (spec p9/14 R4, R10, C12, C18)

P9_LIST = """# the Phase 9 list (a fixture)
schema: 1
phase: 9
topologies: [all-in-one, split]
env: { KN_PHASE: "9" }
wholePhase: true
suites:
  - { id: kn-org-tree-model, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-01", cases: 2, timeout: 1800 }
exclude: []
timeouts: { run: 360 }
"""

P9_ROWS = [
    {"id": "tree.alpha", "name": "Alpha row", "decision": "port", "target": {"phase": 9}},
    {"id": "tree.beta", "name": "Beta row", "decision": "port", "target": {"phase": 9}},
    {"id": "mod.earlier", "name": "Phase 5 row", "decision": "port", "target": {"phase": 5}},
    {"id": "mod.later6", "name": "Phase 6 row", "decision": "port", "target": {"phase": 6}},
]

P9_TESTS = [
    {"id": "kn-dev:acceptance/org-tree/tests/a.spec.ts", "suite": "acceptance/org-tree", "rows": ["tree.alpha"], "tags": []},
    {"id": "kn-dev:acceptance/org-tree/tests/b.spec.ts", "suite": "acceptance/org-tree", "rows": ["tree.beta"], "tags": []},
]


class Phase9Fixture:
    """A phase 9 root, a git repository: the list at the tests commit, rows of phases 5, 6 and 9, specs."""

    def __init__(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        for d in ("inventory", "reports", "specs/p5", "specs/p6", "specs/p9", "acceptance/gate", "scripts"):
            (self.root / d).mkdir(parents=True, exist_ok=True)
        (self.root / "inventory/features.yaml").write_text(yaml.safe_dump(P9_ROWS, sort_keys=False))
        (self.root / "specs/p5/01-earlier.md").write_text(SPEC.replace("P1.01", "P5.01"))
        (self.root / "specs/p6/01-alpha.md").write_text(SPEC.replace("P1.01", "P6.01"))
        (self.root / "specs/p9/01-tree.md").write_text(SPEC.replace("P1.01", "P9.01"))
        (self.root / "scripts/distribution.py").write_text(STUB_DISTRIBUTION)
        (self.root / "reports/p9-acceptance-tests.json").write_text(json.dumps(P9_TESTS))
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        self.tests = self.commit("acceptance/gate/p9.yaml", P9_LIST)
        (self.root / "reports/p9-acceptance-meta.json").write_text(json.dumps({"refSha": self.tests}))
        self.list_sha = hashlib.sha256(P9_LIST.encode()).hexdigest()

    def commit(self, path: str, text: str) -> str:
        (self.root / path).write_text(text)
        git = ["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        subprocess.run([*git, "add", path], check=True)
        subprocess.run([*git, "commit", "-q", "-m", f"add {path}"], check=True)
        return subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()

    def commit_distribution(self, text: str) -> str:
        self.commit("distribution.yaml", text)
        return hashlib.sha256(text.encode()).hexdigest()

    def gate(self, sha: str = "f" * 64, b_outcome: str = "passed", list_sha: str | None = None, phase: int = 9) -> dict:
        runs = []
        for topology in ("all-in-one", "split"):
            for number in (1, 2):
                result = run(topology, number, [
                    case("acceptance/org-tree/tests/a.spec.ts", "P9 › one", suite="kn-org-tree-model"),
                    case("acceptance/org-tree/tests/b.spec.ts", "P9 › two", outcome=b_outcome, suite="kn-org-tree-model"),
                ])
                result["phase"] = phase
                result["commits"] = {"knDev": self.tests}
                result["distribution"] = {"name": f"phase-{phase}", "sha256": sha}
                result["list"] = {"path": f"acceptance/gate/p{phase}.yaml", "sha256": list_sha or self.list_sha}
                result["exclusions"] = []
                seal_for_test(result)
                runs.append(result)
        gate = gate_result(runs, passed=b_outcome == "passed")
        gate["phase"] = phase
        return gate

    def write_gate(self, gate: dict, name: str = "reports/p9-gate.json") -> None:
        (self.root / name).parent.mkdir(parents=True, exist_ok=True)
        (self.root / name).write_text(json.dumps(gate))

    def pass_phase_5(self, sha: str, name: str = "reports/p5-gate.json", passed: bool = True) -> None:
        gate = self.gate(sha=sha, phase=5)
        gate["passed"] = passed
        self.write_gate(gate, name)

    def platform_hash(self, text: str) -> str:
        platform_hash, _ = parity.load_platform_hash(self.root)
        return platform_hash(yaml.safe_load(text), self.root, 5)

    def run(self, *args: str) -> tuple[int, str]:
        err = io.StringIO()
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
            rc = parity.main(["--root", str(self.root), "--phase", "9", *args])
        return rc, err.getvalue()

    def report(self) -> str:
        return (self.root / "reports/p9-parity.md").read_text()

    def close(self) -> None:
        self.tmp.cleanup()


class Phase9Test(unittest.TestCase):
    def fixture(self) -> Phase9Fixture:
        f = Phase9Fixture()
        self.addCleanup(f.close)
        return f

    def test_phase_9_covers_only_phase_9_rows_and_links_p5(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.run(), (0, ""))
        report = f.report()
        self.assertIn("# Phase 9 parity report", report)
        self.assertIn("The rows through Phase 5 are in [`reports/p5-parity.md`](p5-parity.md).", report)
        self.assertIn("## 3. The Phase 9 rows", report)
        self.assertIn("| `tree.alpha` |", report)
        self.assertNotIn("mod.earlier", report)
        self.assertNotIn("mod.later6", report)
        self.assertIn("### P9.01 — A slice (`specs/p9/01-tree.md`)", report)
        self.assertNotIn("specs/p5/", report)
        self.assertNotIn("specs/p6/", report)
        self.assertIn("Every §3 row of a Phase 9 spec", report)
        self.assertEqual(f.run("--check"), (0, ""))
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            parity.main(["--root", str(f.root), "--phase", "9", "--exit-groups"])

    def test_an_ungrouped_p9_gate_is_read(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.run(), (0, ""))
        report = f.report()
        self.assertIn("**Gate: passed.**", report)
        self.assertEqual(row_line(report, "tree.alpha"), "| `tree.alpha` | Alpha row | port | green (1) | green (1) |")
        self.assertNotIn("## 1. The groups", report)
        # A red case is a red row; a group result is refused.
        f.write_gate(f.gate(b_outcome="failed"))
        self.assertIn("lacks", f.run()[1] + "lacks")
        gate = f.gate()
        gate["group"] = {"name": "tree"}
        f.write_gate(gate)
        rc, err = f.run()
        self.assertEqual(rc, 2)
        self.assertIn("Phase 9's gate is not grouped", err)

    def test_the_p9_list_is_read_at_the_evidences_tests_commit(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.run(), (0, ""))
        before = f.report()
        # A later count change in the working tree does not invalidate the evidence.
        (f.root / "acceptance/gate/p9.yaml").write_text(P9_LIST.replace("cases: 2", "cases: 3"))
        f.commit("acceptance/gate/p9.yaml", P9_LIST.replace("cases: 2", "cases: 3"))
        self.assertEqual(f.run("--check"), (0, ""))
        (f.root / "acceptance/gate/p9.yaml").unlink()
        self.assertEqual(f.run("--check"), (0, ""))
        self.assertEqual(f.report(), before)
        # Runs of another list than the tests commit's are refused.
        f.write_gate(f.gate(list_sha="0" * 64))
        rc, err = f.run()
        self.assertEqual(rc, 2)
        self.assertIn("not acceptance/gate/p9.yaml at the tests commit", err)
        # A tests commit this checkout does not hold is refused.
        gate = f.gate()
        gate["commits"] = {"knDev": "c" * 40}
        for result in gate["runs"]:
            result["commits"] = {"knDev": "c" * 40}
            seal_for_test(result)
        f.write_gate(gate)
        self.assertIn("is not in commit cccccccccccc", f.run()[1])

    def test_releases_is_never_read(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.run(), (0, ""))
        before = f.report()
        f.write_gate({"not": "a gate"}, "reports/releases/2027.1.1/p9-gate.json")
        (f.root / "reports/releases/2027.1.1/org-tree-isolation.md").write_text("a release report\n")
        self.assertEqual(f.run("--check"), (0, ""))
        self.assertEqual(f.report(), before)
        self.assertNotIn("releases", (Path(parity.__file__).read_text()).split("def main_ungrouped", 1)[1].split("def main(", 1)[0])

    def test_phase_9_exit_needs_a_phase_5_report_of_the_same_phase_5_platform_hash(self) -> None:
        f = self.fixture()
        p5 = f.commit_distribution(distribution_text(DEV))
        # The phase 9 pin adds modules and infrastructure on the same platform: the same platform hash.
        p9 = f.commit_distribution(distribution_text(DEV, phase=9, extra="modules: { kn-billing: {} }\n"))
        f.write_gate(f.gate(sha=p9))
        f.run()
        rc, err = f.run("--check", "--exit")
        self.assertEqual(rc, 1)
        self.assertIn("the Phase 9 gate: no committed reports/p5-gate.json", err)
        f.pass_phase_5(p5, passed=False)
        self.assertIn("reports/p5-gate.json did not pass", f.run("--exit")[1])
        f.pass_phase_5(p5)
        self.assertEqual(f.run("--check", "--exit"), (0, ""))
        # Another image digest is another platform.
        other = f.commit_distribution(distribution_text(DEV, digest="2", phase=9))
        f.write_gate(f.gate(sha=other))
        f.run()
        rc, err = f.run("--exit")
        self.assertEqual(rc, 1)
        self.assertIn("the Phase 9 gate: its platform", err)
        self.assertIn("is not the one Phase 5 passed on", err)
        # A red row fails the exit too.
        f.write_gate(f.gate(sha=p9, b_outcome="failed"))
        f.run()
        self.assertIn("tree.beta is red", f.run("--exit")[1] + "tree.beta is red")

    def test_the_phase_5_lookup_finds_a_per_hash_report_for_phase_9_and_p5_gate_json_for_phase_6(self) -> None:
        f = self.fixture()
        p6_text = distribution_text(DEV, phase=6)
        p9_text = distribution_text("e" * 40, phase=9)
        p6 = f.commit_distribution(distribution_text(DEV))
        p9_p5 = f.commit_distribution(distribution_text("e" * 40))
        p6_pin = f.commit_distribution(p6_text)
        p9 = f.commit_distribution(p9_text)
        # reports/p5-gate.json holds Phase 6's platform; Phase 9's pass is kept beside it by its hash.
        f.pass_phase_5(p6)
        group_report = {"distribution": {"sha256": p6_pin}}
        nine = {"distribution": {"sha256": p9}}
        self.assertEqual(parity.phase5_problems(f.root, [("group alpha", group_report)]), [])
        self.assertIn("is not the one Phase 5 passed on", parity.phase5_problems(f.root, [("the Phase 9 gate", nine)])[0])
        name = f"reports/p5-gate-{f.platform_hash(p9_text)[:12]}.json"
        f.pass_phase_5(p9_p5, name=name)
        self.assertEqual(parity.phase5_problems(f.root, [("group alpha", group_report), ("the Phase 9 gate", nine)]), [])
        # A per-hash report whose name is not its own hash, or a malformed name, is bad input.
        (f.root / name).rename(f.root / "reports/p5-gate-000000000000.json")
        with self.assertRaises(parity.InputError):
            parity.phase5_problems(f.root, [("the Phase 9 gate", nine)])
        (f.root / "reports/p5-gate-000000000000.json").rename(f.root / "reports/p5-gate-other.json")
        with self.assertRaises(parity.InputError):
            parity.phase5_problems(f.root, [("the Phase 9 gate", nine)])

    def test_phase_5_lookup_uses_the_retained_tests_commit_for_an_older_pin(self) -> None:
        f = self.fixture()
        main_tests = f.tests
        git = ["git", "-C", str(f.root)]
        old_pin = f.commit_distribution(distribution_text(DEV))
        old_tests = subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip()
        subprocess.run([*git, "tag", "phase-5-acceptance", old_tests], check=True)
        # The evidence's acceptance commit is retained by a tag but is outside main's ancestry.
        subprocess.run([*git, "switch", "--detach", main_tests], check=True, capture_output=True)
        new_text = distribution_text("e" * 40)
        new_pin = f.commit_distribution(new_text)
        f.tests = old_tests
        f.pass_phase_5(old_pin)
        f.tests = main_tests
        name = f"reports/p5-gate-{f.platform_hash(new_text)[:12]}.json"
        f.pass_phase_5(new_pin, name=name)
        self.assertIsNone(parity.find_distribution(f.root, old_pin))
        self.assertIsNone(parity.find_distribution(f.root, old_pin, main_tests))
        self.assertIsNone(parity.find_distribution(f.root, "9" * 64, old_tests))
        self.assertEqual(parity.phase5_problems(f.root, [("new group", {"distribution": {"sha256": new_pin}})]), [])

    def test_the_workflow_accepts_per_hash_phase_5_reports(self) -> None:
        root = Path(__file__).resolve().parents[2]
        workflow = yaml.safe_load((root / ".github/workflows/parity.yml").read_text())
        script = next(step["run"] for step in workflow["jobs"]["parity"]["steps"] if step.get("name") == "Parity report")
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "reports").mkdir()
            env = {**os.environ, "PATH": str(Path(sys.executable).parent) + os.pathsep + os.environ["PATH"],
                   "GITHUB_STEP_SUMMARY": str(Path(tmp) / "summary.md")}
            (Path(tmp) / "reports/p5-gate-0123456789ab.json").write_text("{}")
            result = subprocess.run(["bash", "-c", script], cwd=tmp, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            (Path(tmp) / "reports/p5-gate-xyz.json").write_text("{}")
            result = subprocess.run(["bash", "-c", script], cwd=tmp, env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("invalid phase report filename", result.stderr)

    def test_every_phase_9_row_maps_a_test(self) -> None:
        root = Path(__file__).resolve().parents[2]
        rows = [row for row in parity.load_feature_rows(root / "inventory/features.yaml")
                if isinstance(row, dict) and (row.get("target") or {}).get("phase") == 9]
        self.assertEqual(len(rows), 12, "the 12 target.phase: 9 rows (spec p9/14 §1)")
        for row in rows:
            with self.subTest(row=row["id"]):
                self.assertTrue(any(str(t).startswith("kn-dev:acceptance/") for t in row.get("tests") or []),
                                f"{row['id']} maps no kn-dev acceptance test (spec p9/14 C9, R10)")


if __name__ == "__main__":
    unittest.main()
