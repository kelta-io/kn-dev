"""Tests of isolation.py (kn-dev spec p9/14 R32–R36): `python3 -m unittest discover -s inventory/gen -p 'test_*.py'`."""

from __future__ import annotations

import contextlib
import copy
import hashlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))

import isolation  # noqa: E402
from test_parity import seal_for_test  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
CATALOG = yaml.safe_load((REPO / isolation.CATALOG).read_text())
SCHEMA = json.loads((REPO / isolation.SCHEMA).read_text())
OPERATIONS = (REPO / isolation.OPERATIONS).read_text()
SEP = isolation.SEP

LIST = """# the Phase 9 list (a fixture)
schema: 1
phase: 9
topologies: [all-in-one, split]
env: { KN_PHASE: "9" }
wholePhase: true
suites:
  - { id: kn-org-tree-model, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-01|@p9-02", cases: 1, timeout: 1800 }
  - { id: kn-org-tree-reach, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-03|@p9-04|@p9-05", cases: 1, timeout: 2700 }
  - { id: kn-org-tree-async, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-06", cases: 1, timeout: 3600 }
  - { id: kn-org-tree-admin, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-07|@p9-08", cases: 1, timeout: 2700 }
  - { id: kn-org-tree-identity, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-09", cases: 1, timeout: 3600 }
  - { id: kn-org-tree-domains, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-10", cases: 1, timeout: 3600 }
  - { id: kn-org-tree-quotas, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-11", cases: 1, timeout: 2700 }
  - { id: kn-org-tree-lifecycle, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-12|@p9-13", cases: 1, timeout: 3600 }
  - { id: kn-org-tree-gate, dir: acceptance/org-tree, fixture: kn-org-tree, grep: "@p9-14", cases: 1, timeout: 3600 }
exclude: []
timeouts: { run: 360 }
"""

# What a run must never leak into the report (R35).
SECRET_ID = "0199aaaa-bbbb-7ccc-8ddd-eeeeffff0000"
SECRET_HOST = "tenant-a.example.test"
SECRET_EMAIL = "acc-person@mail.example.test"


def tag_of(case_id: str) -> str:
    file, _, title = case_id.partition(SEP)
    if "/gate-" in file:
        return "p9-14"
    return "p9-" + title.split(" ", 1)[0].split(".", 1)[1]


def listing(case_ids: list[str]) -> dict:
    """A `playwright test --list --reporter=json` report of the suite holding these cases."""
    files: dict[str, dict] = {}
    for case_id in case_ids:
        file, _, title = case_id.partition(SEP)
        name = file.split("acceptance/org-tree/tests/", 1)[1]
        node = files.setdefault(name, {"title": name, "file": name, "specs": [], "suites": []})
        *describes, leaf = title.split(SEP)
        for describe in describes:
            child = next((s for s in node["suites"] if s["title"] == describe), None)
            if child is None:
                child = {"title": describe, "file": name, "specs": [], "suites": []}
                node["suites"].append(child)
            node = child
        node["specs"].append({"title": leaf, "file": name, "tags": [tag_of(case_id)], "tests": [{}]})
    return {"config": {"rootDir": "/work/kn-dev/acceptance/org-tree/tests"}, "suites": list(files.values())}


def reseal(run: dict) -> None:
    """Seals a run again after a test changed it, its verdict recomputed."""
    run["passed"] = not run["problems"] and all(not c["gate"] or c["outcome"] == "passed" for c in run["cases"])
    seal_for_test(run)


def all_cases(catalog: dict = CATALOG) -> list[str]:
    return isolation.claim_cases(catalog)


class Fixture:
    """A kn-dev root in git: the platform commit (operations, catalog, list), then the tests commit,
    then distribution.yaml naming the platform commit."""

    def __init__(self, catalog: dict = CATALOG) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        self.write(isolation.OPERATIONS, OPERATIONS)
        self.write(isolation.SCHEMA, json.dumps(SCHEMA, indent=2))
        self.write(isolation.CATALOG, yaml.safe_dump(catalog, sort_keys=False, allow_unicode=True))
        self.write(isolation.LIST, LIST)
        self.platform = self.commit("the platform")
        self.tests = self.platform
        self.list_sha = hashlib.sha256(LIST.encode()).hexdigest()
        self.pin()

    def write(self, path: str, text: str) -> None:
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def commit(self, message: str) -> str:
        git = ["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        subprocess.run([*git, "add", "-A"], check=True)
        subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", message], check=True)
        return subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()

    def pin(self) -> None:
        text = (f"schema: 2\nphase: 9\nname: phase-9\nplatform: {{ commit: {self.platform} }}\n"
                f"images: {{ kn: {{ digest: 'sha256:{'1' * 64}' }} }}\n")
        self.write("distribution.yaml", text)
        self.commit("pin")
        self.distribution_sha = hashlib.sha256(text.encode()).hexdigest()

    def run_verdict(self, topology: str, number: int, attempt: int = 1, failed: set[str] = frozenset(),
                    missing: set[str] = frozenset(), list_sha: str | None = None) -> dict:
        cases = []
        for case_id in all_cases():
            if case_id in missing:
                continue
            file, _, title = case_id.partition(SEP)
            cases.append({"suite": "kn-org-tree-gate", "id": case_id, "file": file, "title": title, "gate": True,
                          "outcome": "failed" if case_id in failed else "passed"})
        cases.append({"suite": "kn-org-tree-gate", "id": "acceptance/org-tree/tests/x.spec.ts › leaks", "gate": True,
                      "file": "acceptance/org-tree/tests/x.spec.ts", "title": "leaks", "outcome": "passed",
                      "detail": f"{SECRET_ID} at {SECRET_HOST} for {SECRET_EMAIL}"})
        passed = not failed
        result = {
            "schema": 1, "kind": "run", "topology": topology, "run": number, "passed": passed,
            "problems": [] if passed else [f"user {SECRET_EMAIL} at {SECRET_HOST}: {SECRET_ID}"], "phase": 9,
            "distribution": {"name": "phase-9", "sha256": self.distribution_sha},
            "commits": {"knDev": self.tests},
            "workflow": {"runId": "4242", "attempt": attempt, "url": f"https://github.invalid/runs/4242/attempts/{attempt}"},
            "startedAt": f"2027-01-0{number}T00:00:00Z", "finishedAt": f"2027-01-0{number}T01:00:00Z",
            "images": [], "list": {"path": isolation.LIST, "sha256": list_sha or self.list_sha},
            "counts": {"gate": len(cases), "passed": sum(c["outcome"] == "passed" for c in cases),
                       "failed": sum(c["outcome"] != "passed" for c in cases), "excluded": 0},
            "suites": [], "exclusions": [], "cases": cases,
        }
        seal_for_test(result)
        return result

    def gate(self, passed: bool = True, **kwargs) -> dict:
        runs = [self.run_verdict(t, n, **kwargs) for t in ("all-in-one", "split") for n in (1, 2)]
        topologies = {}
        for r in runs:
            topologies.setdefault(r["topology"], {"passed": passed, "runs": []})["runs"].append(
                {"runId": r["workflow"]["runId"], "attempt": r["workflow"]["attempt"], "run": r["run"], "passed": r["passed"]})
        return {"schema": 1, "kind": "gate", "phase": 9, "passed": passed, "reasons": [] if passed else ["split failed"],
                "generatedAt": "2027-01-03T00:00:00Z", "distribution": runs[0]["distribution"],
                "commits": runs[0]["commits"], "topologies": topologies, "runs": runs}

    def write_gate(self, gate: dict, release: str | None = None) -> Path:
        gate_path, _ = isolation.paths_of(release)
        self.write(str(gate_path), json.dumps(gate))
        return self.root / gate_path

    def main(self, *args: str) -> tuple[int, str]:
        err = io.StringIO()
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
            rc = isolation.main(["--root", str(self.root), *args])
        return rc, err.getvalue()

    def report(self, release: str | None = None) -> str:
        return (self.root / isolation.paths_of(release)[1]).read_text()

    def close(self) -> None:
        self.tmp.cleanup()


def problems_of(catalog: dict) -> list[str]:
    ops = isolation.operations_of(json.loads(OPERATIONS))
    return isolation.catalog_problems(catalog, SCHEMA, ops)


class CatalogTest(unittest.TestCase):
    """R32, C10: the catalog's schema and closed lists."""

    def test_the_committed_catalog_holds(self) -> None:
        self.assertEqual(problems_of(CATALOG), [])

    def test_a_closed_list_item_without_a_claim_is_refused(self) -> None:
        for kind, item in (("surface", "documents"), ("attempt", "E11"), ("session", "switch")):
            with self.subTest(item=item):
                catalog = copy.deepcopy(CATALOG)
                catalog["claims"] = [c for c in catalog["claims"] if not (c["kind"] == kind and c["item"] == item)]
                catalog["notClaimed"].append({"id": "spare", "statement": "covers the dropped operations",
                                              "reason": "only so the operation check stays quiet",
                                              "operations": ["openapi/core/documents.yaml"]})
                self.assertIn(f"the {kind} {item} has no claim", problems_of(catalog))
        # A mechanism of the closed list without its paragraph.
        catalog = copy.deepcopy(CATALOG)
        catalog["mechanisms"].pop("ceiling")
        self.assertTrue(any("ceiling" in p for p in problems_of(catalog)))

    def test_a_surface_claim_without_a_sibling_blind_and_an_ancestor_sees_case_is_refused_unless_root_only(self) -> None:
        catalog = copy.deepcopy(CATALOG)
        records = next(c for c in catalog["claims"] if c["id"] == "records")
        records["cases"] = [c for c in records["cases"] if c["role"] != "ancestor-sees"]
        self.assertIn("claim records: a surface claim needs a sibling-blind and an ancestor-sees case, "
                      "or a rootOnly reason and a refused case", problems_of(catalog))
        # rootOnly with a refused case stands in for both.
        records["rootOnly"] = "a fixture: no node reads these records at all"
        self.assertEqual(problems_of(catalog), [])
        records["cases"] = [c for c in records["cases"] if c["role"] != "refused"]
        self.assertIn("claim records: a rootOnly surface needs a `refused` case", problems_of(catalog))

    def test_the_schema_refuses_an_unknown_mechanism(self) -> None:
        catalog = copy.deepcopy(CATALOG)
        catalog["claims"][0]["mechanisms"].append("hope")
        self.assertTrue(any("'hope' is not one of" in p for p in problems_of(catalog)), problems_of(catalog))
        catalog = copy.deepcopy(CATALOG)
        catalog["mechanisms"]["hope"] = "a paragraph long enough to pass the length rule of the schema."
        self.assertTrue(problems_of(catalog))
        catalog = copy.deepcopy(CATALOG)
        catalog["claims"][0]["item"] = "telepathy"
        self.assertTrue(any("'telepathy' is not one of" in p for p in problems_of(catalog)))


class LintTest(unittest.TestCase):
    """R33: the working catalog against the listing, p9.yaml and tree-operations.json."""

    def fixture(self, catalog: dict = CATALOG) -> Fixture:
        f = Fixture(catalog)
        self.addCleanup(f.close)
        return f

    def lint(self, f: Fixture, cases: list[str]) -> tuple[int, str]:
        path = f.root / "listing.json"
        path.write_text(json.dumps(listing(cases)))
        return f.main("lint", "--listing", str(path))

    def test_lint_passes_on_the_committed_catalog(self) -> None:
        f = self.fixture()
        self.assertEqual(self.lint(f, all_cases()), (0, ""))

    def test_lint_refuses_a_case_id_the_listing_does_not_hold(self) -> None:
        f = self.fixture()
        dropped = all_cases()[0]
        rc, err = self.lint(f, all_cases()[1:])
        self.assertEqual(rc, 1)
        self.assertIn(f"{dropped}: no listing holds this case", err)

    def test_lint_refuses_a_case_p9_yaml_does_not_select(self) -> None:
        f = self.fixture()
        f.write(isolation.LIST, LIST.replace('grep: "@p9-14"', 'grep: "@p9-15"'))
        rc, err = self.lint(f, all_cases())
        self.assertEqual(rc, 1)
        self.assertIn("gate-sessions.spec.ts › P9.14 gate sessions › removing the B1 assignment ends B1 and keeps A1: "
                      "acceptance/gate/p9.yaml selects no such case", err)
        # An excluded case proves nothing either.
        f.write(isolation.LIST, LIST.replace("exclude: []", 'exclude:\n  - { case: "acceptance/org-tree/tests/gate-sessions.spec.ts › *", '
                                             'why: "a fixture exclusion", status: proposed }'))
        rc, err = self.lint(f, all_cases())
        self.assertEqual(rc, 1)
        self.assertIn("excludes it", err)

    def test_lint_refuses_a_reach_self_or_subtree_admin_operation_no_claim_or_not_claimed_names(self) -> None:
        for ref, scope in (("search", "reach"), ("getMe", "self"), ("listUsersAsNodeAdmin", "subtree-admin")):
            with self.subTest(op=ref):
                catalog = copy.deepcopy(CATALOG)
                for claim in catalog["claims"]:
                    if ref in claim.get("operations", []):
                        claim["operations"].remove(ref)
                    if ref == "getMe" and "openapi/core/me.yaml" in claim.get("operations", []):
                        claim["operations"].remove("openapi/core/me.yaml")
                        claim["operations"] += ["listMyOrgAssignments", "getMyPermissions", "updateMe"]  # p8/27: PATCH /api/me is also self-scoped
                    if ref == "listUsersAsNodeAdmin" and "openapi/core/org-admin.yaml" in claim.get("operations", []):
                        ops = [o for o in json.loads(OPERATIONS)["operations"] if o["file"] == "openapi/core/org-admin.yaml"]
                        claim["operations"].remove("openapi/core/org-admin.yaml")
                        claim["operations"] += [o["operationId"] for o in ops if o["operationId"] != ref]
                f = self.fixture(catalog)
                rc, err = self.lint(f, all_cases())
                self.assertEqual(rc, 1)
                self.assertIn(f"{ref} (", err)
                self.assertIn(f"is tagged {scope}: no surface claim or notClaimed entry names it", err)
                # A notClaimed entry naming it with a reason is enough.
                catalog["notClaimed"].append({"id": "spare", "statement": f"{ref} is not claimed here",
                                              "reason": "a fixture reason for the test", "operations": [ref]})
                f.write(isolation.CATALOG, yaml.safe_dump(catalog, sort_keys=False, allow_unicode=True))
                self.assertEqual(self.lint(f, all_cases()), (0, ""))
        # A name that resolves to no operation.
        catalog = copy.deepcopy(CATALOG)
        catalog["claims"][0]["operations"].append("noSuchOperation")
        self.assertIn("noSuchOperation names no operation", "\n".join(problems_of(catalog)))


class GenerateTest(unittest.TestCase):
    """R34, R35: the report is a function of the evidence."""

    def fixture(self) -> Fixture:
        f = Fixture()
        self.addCleanup(f.close)
        return f

    def test_generate_refuses_a_gate_that_did_not_pass(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate(passed=False))
        rc, err = f.main("generate")
        self.assertEqual(rc, 2)
        self.assertIn("the gate did not pass", err)
        self.assertFalse((f.root / isolation.REPORT).exists())

    def test_refuses_a_claim_case_missing_from_a_bound_run_or_not_passed_in_it(self) -> None:
        case_id = all_cases()[3]
        f = self.fixture()
        gate = f.gate()
        gate["runs"][3]["cases"] = [c for c in gate["runs"][3]["cases"] if c["id"] != case_id]
        reseal(gate["runs"][3])
        f.write_gate(gate)
        rc, err = f.main("generate")
        self.assertEqual(rc, 2)
        self.assertIn(f"a claim's case is missing from run 2 on split: {case_id}", err)
        gate = f.gate()
        for c in gate["runs"][0]["cases"]:
            if c["id"] == case_id:
                c["outcome"] = "skipped"
        reseal(gate["runs"][0])
        f.write_gate(gate)
        rc, err = f.main("generate")
        self.assertEqual(rc, 2)
        # A gate case that did not pass fails its run, so the pair no longer binds.
        self.assertIn("lacks two matching sealed passing runs", err)
        self.assertFalse((f.root / isolation.REPORT).exists())
        gate = f.gate()
        for c in gate["runs"][1]["cases"]:
            if c["id"] == case_id:
                c["gate"] = False
        reseal(gate["runs"][1])
        f.write_gate(gate)
        self.assertIn("is not a gate case in run 2 on all-in-one", f.main("generate")[1])

    def test_counts_only_the_bound_pair_not_a_failed_attempt_of_the_same_workflow_run(self) -> None:
        f = self.fixture()
        gate = f.gate()
        case_id = all_cases()[0]
        # Attempt 1 of the same workflow run failed the case on split; the bound pair is attempt 2's.
        failed = f.run_verdict("split", 1, attempt=1, failed={case_id})
        for ref in gate["topologies"]["split"]["runs"]:
            ref["attempt"] = 2
        for run in gate["runs"]:
            if run["topology"] == "split":
                run["workflow"]["attempt"] = 2
                run["workflow"]["url"] = "https://github.invalid/runs/4242/attempts/2"
                reseal(run)
        gate["runs"].append(failed)
        f.write_gate(gate)
        self.assertEqual(f.main("generate"), (0, ""))
        report = f.report()
        self.assertIn("| split | 1 | [4242](https://github.invalid/runs/4242/attempts/2) | 2 |", report)
        self.assertNotIn("failed", report.split("## 8. The case index", 1)[1])

    def test_refuses_a_list_hash_other_than_the_runs(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate(list_sha="0" * 64))
        rc, err = f.main("generate")
        self.assertEqual(rc, 2)
        self.assertIn("not acceptance/gate/p9.yaml at the tests commit", err)

    def test_reads_the_catalog_and_list_at_the_tests_commit_and_tree_operations_json_at_the_platform_commit(self) -> None:
        f = self.fixture()
        # The tests commit, after the platform commit, rewrites the preamble.
        catalog = copy.deepcopy(CATALOG)
        catalog["preamble"] = "The tests commit's preamble, which the report must carry, and no other one."
        f.write(isolation.CATALOG, yaml.safe_dump(catalog, sort_keys=False, allow_unicode=True))
        f.tests = f.commit("the tests")
        f.write_gate(f.gate())
        # The working tree holds yet another catalog, list and operations file: none is read.
        f.write(isolation.CATALOG, "not: a catalog\n")
        f.write(isolation.LIST, "not: a list\n")
        f.write(isolation.OPERATIONS, "{}")
        self.assertEqual(f.main("generate"), (0, ""))
        report = f.report()
        self.assertIn("The tests commit's preamble", report)
        self.assertIn(f"- Platform commit: `{f.platform}`", report)
        self.assertIn(f"- Tests commit: `{f.tests}`", report)

    def test_refuses_tree_operations_json_that_differs_between_the_two(self) -> None:
        f = self.fixture()
        ops = json.loads(OPERATIONS)
        ops["operations"][0]["tree"] = {"scope": "root-only"}
        f.write(isolation.OPERATIONS, json.dumps(ops))
        f.tests = f.commit("the tests change an operation's scope")
        f.write_gate(f.gate())
        rc, err = f.main("generate")
        self.assertEqual(rc, 2)
        self.assertIn("differs between the platform commit", err)

    def test_the_same_inputs_give_the_same_bytes(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.main("generate"), (0, ""))
        first = f.report()
        self.assertEqual(f.main("generate"), (0, ""))
        self.assertEqual(f.report(), first)
        # Nothing of the working tree but the evidence enters: an unrelated working-tree change keeps the bytes.
        f.write("README.md", "an unrelated change\n")
        f.write(isolation.CATALOG, "not: a catalog\n")
        self.assertEqual(f.main("generate"), (0, ""))
        self.assertEqual(f.report(), first)

    def test_the_report_holds_every_section(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.main("generate"), (0, ""))
        report = f.report()
        for heading in ("# Org-tree isolation report", "## 1. The run", "## 2. The model in brief", "## 3. What is isolated",
                        "## 4. Escalation attempts", "## 5. Sessions", "## 6. How", "## 7. What is not claimed",
                        "## 8. The case index"):
            self.assertIn(heading, report)
        self.assertIn(f"`distribution.yaml` sha256 `{f.distribution_sha}`", report)
        self.assertIn(f"- Gate list: `acceptance/gate/p9.yaml` sha256 `{f.list_sha}`", report)
        for claim in CATALOG["claims"]:
            self.assertIn(f"| `{claim['item']}` | ", report)
        for mechanism in CATALOG["mechanisms"]:
            self.assertIn(f"- **`{mechanism}`**", report)
        ops = json.loads(OPERATIONS)["operations"]
        reach = sum(1 for op in ops if op["tree"]["scope"] == "reach")
        self.assertIn(f"| `reach` | {reach} |", report)
        self.assertIn("| untagged | 0 |", report)
        self.assertIn("There is no customer lockbox in this release.", report)
        self.assertNotIn("Release:", report)

    def test_a_release_report_names_its_version(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate(), release="2027.1.2")
        self.assertEqual(f.main("generate", "--release", "2027.1.2"), (0, ""))
        report = f.report("2027.1.2")
        self.assertIn("# Org-tree isolation report: platform v2027.1.2", report)
        self.assertIn("- Release: platform v2027.1.2", report)
        self.assertIn("`reports/releases/2027.1.2/p9-gate.json`", report)
        self.assertFalse((f.root / isolation.REPORT).exists(), "a release writes only its own report")
        self.assertEqual(f.main("generate", "--release", "../x")[0], 2)

    def test_the_report_names_no_id_host_or_email_of_the_run(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        self.assertEqual(f.main("generate"), (0, ""))
        report = f.report()
        for leak in (SECRET_ID, SECRET_HOST, SECRET_EMAIL, "leaks"):
            self.assertNotIn(leak, report)


class CheckTest(unittest.TestCase):
    """R36: --check regenerates every committed report from its own evidence."""

    def fixture(self) -> Fixture:
        f = Fixture()
        self.addCleanup(f.close)
        return f

    def test_check_with_nothing_committed_passes(self) -> None:
        self.assertEqual(self.fixture().main("--check"), (0, ""))

    def test_check_fails_on_a_hand_edit(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        f.main("generate")
        self.assertEqual(f.main("--check"), (0, ""))
        path = f.root / isolation.REPORT
        path.write_text(path.read_text().replace("proved", "proven", 1))
        rc, err = f.main("--check")
        self.assertEqual(rc, 1)
        self.assertIn("reports/org-tree-isolation.md differs from what isolation.py generates", err)

    def test_check_fails_on_a_report_without_its_gate_evidence(self) -> None:
        f = self.fixture()
        f.write(str(isolation.REPORT), "# Org-tree isolation report\n")
        rc, err = f.main("--check")
        self.assertEqual(rc, 1)
        self.assertIn("has no gate evidence beside it", err)
        f.write(str(isolation.RELEASES / "2027.1.1" / "org-tree-isolation.md"), "# a release report\n")
        self.assertIn("reports/releases/2027.1.1/org-tree-isolation.md has no gate evidence", f.main("--check")[1])
        # Evidence without its report fails too.
        (f.root / isolation.REPORT).unlink()
        f.write_gate(f.gate())
        self.assertIn("has no isolation report beside it", f.main("--check")[1])

    def test_check_checks_every_release_report(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        f.main("generate")
        for version in ("2027.1.1", "2027.2.1"):
            f.write_gate(f.gate(), release=version)
            self.assertEqual(f.main("generate", "--release", version), (0, ""))
        self.assertEqual(f.main("--check"), (0, ""))
        path = f.root / isolation.paths_of("2027.2.1")[1]
        path.write_text(path.read_text() + "\nan edit\n")
        rc, err = f.main("--check")
        self.assertEqual(rc, 1)
        self.assertIn("reports/releases/2027.2.1/org-tree-isolation.md differs", err)
        self.assertNotIn("2027.1.1", err)

    def test_a_catalog_edit_after_the_run_leaves_check_green(self) -> None:
        f = self.fixture()
        f.write_gate(f.gate())
        f.main("generate")
        catalog = copy.deepcopy(CATALOG)
        catalog["preamble"] = "A later edit of the catalog, committed after the run, which the report must not carry."
        f.write(isolation.CATALOG, yaml.safe_dump(catalog, sort_keys=False, allow_unicode=True))
        f.commit("a later catalog")
        self.assertEqual(f.main("--check"), (0, ""))
        self.assertNotIn("A later edit", f.report())

    def test_the_workflows_run_check_and_lint(self) -> None:
        parity = yaml.safe_load((REPO / ".github/workflows/parity.yml").read_text())
        runs = [step.get("run", "") for step in parity["jobs"]["parity"]["steps"]]
        self.assertIn("python inventory/gen/isolation.py --check", runs)
        acceptance = (REPO / ".github/workflows/acceptance.yml").read_text()
        self.assertIn("inventory/gen/isolation.py lint", acceptance)


if __name__ == "__main__":
    unittest.main()
