"""Fail-closed source and official receipt binding for p5/23 R4a."""
from __future__ import annotations

import copy
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

import parity
from split_fixture_evidence import FIXTURES, LIST, DISTRIBUTION, authorize, source_proof, verify_proof
from test_parity import case, gate_result, run, seal_for_test


class SplitFixtureEvidenceTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Gate test")
        self.git("config", "user.email", "gate@example.invalid")
        self.write(LIST, yaml.safe_dump({"phase": 5, "topologies": ["all-in-one", "split"],
            "suites": [{"id": "kn-conformance-p5", "dir": "acceptance/modules",
                        "topologies": ["split"], "probes": {"conformance-p5.sh": 66}}]}))
        self.write(DISTRIBUTION, "platform: pinned\n")
        self.write("runtime.rs", "unchanged\n")
        for fixture, canonical in FIXTURES.items():
            self.write(fixture, '{"routes":{}}\n')
            self.write(canonical, '{"routes":{"required":{"request":{"method":"POST"}}}}\n')
        self.base = self.commit("original split fixtures")
        for fixture, canonical in FIXTURES.items():
            self.write(fixture, (self.root / canonical).read_text())
        self.target = self.commit("correct split fixtures")
        self.previous = {"runId": "100", "attempt": 1}
        self.split = {"runId": "101", "attempt": 1}
        self.proof = {**source_proof(self.root, self.base, self.target),
                      "previous": self.previous, "split": self.split}

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.root), *args], stderr=subprocess.STDOUT, text=True).strip()

    def write(self, file, contents):
        path = self.root / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents)

    def commit(self, message):
        self.git("add", ".")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def test_only_canonical_split_fixture_changes_are_proved(self):
        self.assertEqual(self.proof["paths"], sorted(FIXTURES))
        verify_proof(self.root, self.proof)
        self.assertRaisesRegex(ValueError, "distinct full source commits", source_proof, self.root, self.base, self.base)
        tampered = {**self.proof, "paths": self.proof["paths"][:1]}
        self.assertRaisesRegex(ValueError, "differs from Git", verify_proof, self.root, tampered)

    def test_runtime_list_distribution_and_guard_changes_are_refused(self):
        for path in ("runtime.rs", LIST, DISTRIBUTION, "acceptance/gate/test/conformance.test.mjs"):
            with self.subTest(path=path):
                self.git("checkout", "--detach", self.target)
                self.write(path, "changed\n")
                change = self.commit("outside fixture inputs")
                self.assertRaisesRegex(ValueError, "outside the split-only fixture allowlist", source_proof, self.root, self.base, change)

    def test_noncanonical_deleted_and_symlink_fixtures_are_refused(self):
        fixture = next(iter(FIXTURES))
        self.write(fixture, '{"routes":{"changed":true}}\n')
        bad = self.commit("noncanonical fixture")
        self.assertRaisesRegex(ValueError, "does not match its canonical", source_proof, self.root, self.base, bad)
        self.git("checkout", "--detach", self.target)
        (self.root / fixture).unlink()
        deleted = self.commit("removed fixture")
        self.assertRaisesRegex(ValueError, "outside the split-only fixture allowlist", source_proof, self.root, self.base, deleted)
        self.git("checkout", "--detach", self.target)
        (self.root / fixture).unlink()
        (self.root / fixture).symlink_to(self.root / FIXTURES[fixture])
        linked = self.commit("linked fixture")
        self.assertRaises(ValueError, source_proof, self.root, self.base, linked)

    def test_requires_a_split_only_probe_in_the_unchanged_list(self):
        self.git("checkout", "--detach", self.base)
        doc = yaml.safe_load((self.root / LIST).read_text())
        doc["suites"][0]["topologies"] = ["all-in-one", "split"]
        self.write(LIST, yaml.safe_dump(doc))
        base = self.commit("not split only")
        for fixture, canonical in FIXTURES.items():
            self.write(fixture, (self.root / canonical).read_text())
        target = self.commit("correct fixtures")
        self.assertRaisesRegex(ValueError, "unchanged split-only", source_proof, self.root, base, target)

    def official(self):
        repo = "kelta-io/kn-dev"
        metadata = {"id": 100, "run_attempt": 1, "head_sha": self.base, "path": ".github/workflows/gate.yml",
                    "event": "workflow_dispatch", "status": "completed", "conclusion": "failure",
                    "repository": {"full_name": repo}, "head_repository": {"full_name": repo}}
        jobs = {"jobs": [{"name": topology, "status": "completed", "conclusion": outcome,
                          "head_sha": self.base, "run_attempt": 1}
                         for topology, outcome in (("all-in-one", "success"), ("split", "failure"))]}
        artifacts = {"artifacts": [{"name": "p5-gate-100-1-all-in-one", "expired": False,
                                   "workflow_run": {"id": 100, "head_sha": self.base}}]}
        return metadata, jobs, artifacts

    def test_requires_the_official_predecessor_job_and_exact_attempt(self):
        metadata, jobs, artifacts = self.official()
        def read(repo, path):
            self.assertEqual(repo, "kelta-io/kn-dev")
            return {"runs/100/attempts/1": metadata, "runs/100/attempts/1/jobs?per_page=100": jobs,
                    "runs/100/artifacts?per_page=100": artifacts}[path]
        self.assertEqual(authorize(self.root, "kelta-io/kn-dev", self.previous, self.split, self.target, read), self.proof)
        for key, wrong in (("path", "other.yml"), ("status", "in_progress"), ("conclusion", "success"),
                           ("run_attempt", 2), ("repository", {"full_name": "another/repo"})):
            with self.subTest(key=key):
                saved = metadata[key]
                metadata[key] = wrong
                self.assertRaisesRegex(ValueError, "completed failed official gate", authorize,
                                       self.root, "kelta-io/kn-dev", self.previous, self.split, self.target, read)
                metadata[key] = saved
        jobs["jobs"][0]["conclusion"] = "failure"
        self.assertRaisesRegex(ValueError, "required all-in-one job", authorize, self.root, "kelta-io/kn-dev",
                               self.previous, self.split, self.target, read)
        jobs["jobs"][0]["conclusion"] = "success"
        artifacts["artifacts"][0]["expired"] = True
        self.assertRaisesRegex(ValueError, "artifact is unavailable or mismatched", authorize,
                               self.root, "kelta-io/kn-dev", self.previous, self.split, self.target, read)

    def passing_report(self):
        runs = []
        for topology, commit, ref in (("all-in-one", self.base, self.previous), ("split", self.target, self.split)):
            for number in (1, 2):
                receipt = run(topology, number, [case("acceptance/api/test.spec.ts", "a case")])
                receipt.update(phase=5, commits={"knDev": commit}, workflow=dict(ref),
                               distribution={"name": "phase-9", "sha256": self.proof["distributionSha256"]},
                               list={"path": LIST, "sha256": self.proof["listSha256"]})
                seal_for_test(receipt)
                runs.append(receipt)
        gate = gate_result(runs)
        gate.update(phase=5, commits={"knDev": self.target}, splitFixtureReuse=copy.deepcopy(self.proof))
        return gate

    def test_inventory_rechecks_the_source_and_original_receipts(self):
        gate = self.passing_report()
        original = copy.deepcopy(gate)
        selected = parity.gate_runs(gate, root=self.root)
        self.assertEqual(len(selected["all-in-one"]), 2)
        self.assertEqual(len(selected["split"]), 2)
        self.assertEqual(gate, original)
        for mutation in (
            lambda g: g.pop("splitFixtureReuse"),
            lambda g: g["splitFixtureReuse"].update(paths=[]),
            lambda g: g["splitFixtureReuse"]["previous"].update(attempt=2),
            lambda g: g["runs"][0]["commits"].update(knDev=self.target),
            lambda g: g["topologies"]["split"]["runs"].pop(),
        ):
            with self.subTest(mutation=mutation):
                altered = copy.deepcopy(original)
                mutation(altered)
                self.assertRaises(parity.InputError, parity.gate_runs, altered, root=self.root)
