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
        for name in ("parity.py", "official_execution.py"):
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


if __name__ == "__main__":
    unittest.main()
