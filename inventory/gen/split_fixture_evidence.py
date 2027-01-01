#!/usr/bin/env python3
"""Phase 5's narrowly scoped split-only native conformance fixture evidence binding.

The proof is recomputed from Git when the workflow authorizes reuse, when the
verdicts merge, and when inventory parity consumes the resulting report.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = {
    f"acceptance/modules/conformance/inputs/{module}.json":
        f"{module}/crates/{module}/kn-conformance.json"
    for module in ("kn-mcp", "kn-observability")
}
LIST = "acceptance/gate/p5.yaml"
DISTRIBUTION = "distribution.yaml"
SHA = re.compile(r"[0-9a-f]{40}")
RUN = re.compile(r"[1-9][0-9]*")
PROOF_KEYS = {"baseCommit", "targetCommit", "paths", "distributionSha256", "listSha256", "previous", "split"}


def git(root: Path, *args: str) -> bytes:
    try:
        result = subprocess.run(["git", "-C", str(root), *args], check=True,
                                capture_output=True, timeout=45)
    except (OSError, subprocess.SubprocessError) as error:
        raise ValueError(f"split fixture evidence: Git could not verify {args[0]}") from error
    return result.stdout


def blob(root: Path, commit: str, path: str) -> bytes:
    if not git(root, "ls-tree", commit, "--", path).startswith(b"100644 blob "):
        raise ValueError(f"split fixture evidence: {path} is not a regular tracked file")
    return git(root, "show", f"{commit}:{path}")


def source_proof(root: Path, base: str, target: str) -> dict:
    """Only modified canonical fixture inputs of the Phase 5 split probe are eligible."""
    if not isinstance(base, str) or not isinstance(target, str) or not SHA.fullmatch(base) or not SHA.fullmatch(target) or base == target:
        raise ValueError("split fixture evidence needs distinct full source commits")
    git(root, "merge-base", "--is-ancestor", base, target)
    changed = git(root, "diff", "--name-status", "--no-renames", "--no-ext-diff", "--ignore-submodules=none", "-z", base, target).split(b"\0")
    if not changed or changed[-1] != b"" or len(changed) < 3 or len(changed) % 2 != 1:
        raise ValueError("split fixture evidence needs a nonempty source diff")
    paths = []
    for status, raw_path in zip(changed[0:-1:2], changed[1:-1:2]):
        path = raw_path.decode("utf-8")
        if status != b"M" or path not in FIXTURES:
            raise ValueError(f"split fixture evidence: change to {path} is outside the split-only fixture allowlist")
        blob(root, base, path)
        if blob(root, target, path) != blob(root, target, FIXTURES[path]):
            raise ValueError(f"split fixture evidence: {path} does not match its canonical native fixture")
        paths.append(path)
    if len(set(paths)) != len(paths):
        raise ValueError("split fixture evidence has duplicate paths")
    old_list = blob(root, base, LIST)
    current_list = blob(root, target, LIST)
    old_distribution = blob(root, base, DISTRIBUTION)
    distribution = blob(root, target, DISTRIBUTION)
    if old_list != current_list or old_distribution != distribution:
        raise ValueError("split fixture evidence requires identical gate list and distribution bytes")
    gate_list = yaml.safe_load(current_list)
    probes = [suite for suite in gate_list.get("suites", []) if suite.get("id") == "kn-conformance-p5"]
    if (gate_list.get("phase") != 5 or gate_list.get("topologies") != ["all-in-one", "split"]
            or "groups" in gate_list or len(probes) != 1
            or probes[0].get("topologies") != ["split"] or probes[0].get("dir") != "acceptance/modules"
            or set(probes[0].get("probes") or {}) != {"conformance-p5.sh"}):
        raise ValueError("split fixture evidence needs the unchanged split-only native Phase 5 probe")
    return {
        "baseCommit": base, "targetCommit": target, "paths": sorted(paths),
        "distributionSha256": hashlib.sha256(distribution).hexdigest(),
        "listSha256": hashlib.sha256(current_list).hexdigest(),
    }


def run_ref(run_id: str, attempt: int) -> dict:
    if not isinstance(run_id, str) or not RUN.fullmatch(run_id) or type(attempt) is not int or attempt < 1:
        raise ValueError("split fixture evidence needs official workflow run ids and positive attempts")
    return {"runId": run_id, "attempt": attempt}


def verify_proof(root: Path, proof: dict) -> None:
    if not isinstance(proof, dict) or set(proof) != PROOF_KEYS:
        raise ValueError("invalid split fixture evidence proof fields")
    actual = source_proof(root, proof["baseCommit"], proof["targetCommit"])
    if any(proof[key] != value for key, value in actual.items()):
        raise ValueError("split fixture evidence proof differs from Git")
    for key in ("previous", "split"):
        ref = proof[key]
        if not isinstance(ref, dict) or set(ref) != {"runId", "attempt"}:
            raise ValueError(f"invalid split fixture evidence {key} workflow reference")
        run_ref(ref["runId"], ref["attempt"])
    if proof["previous"]["runId"] == proof["split"]["runId"]:
        raise ValueError("split fixture evidence needs distinct official workflow runs")


def verify_report(root: Path, gate: dict) -> dict:
    """Recompute the source proof and bind each unmodified receipt to its own commit/job."""
    proof = gate.get("splitFixtureReuse")
    verify_proof(root, proof)
    if gate.get("phase") != 5 or "group" in gate or gate.get("commits") != {"knDev": proof["targetCommit"]}:
        raise ValueError("split fixture evidence belongs only to the target Phase 5 gate")
    distribution = gate.get("distribution") or {}
    if distribution.get("sha256") != proof["distributionSha256"]:
        raise ValueError("split fixture evidence distribution differs from the report")
    runs = gate.get("runs") or []
    if gate.get("passed") and len(runs) != 4:
        raise ValueError("passing split fixture evidence needs exactly four official run receipts")
    if gate.get("passed") and any(exclusion.get("status") == "proposed" for run in runs for exclusion in run.get("exclusions", [])):
        raise ValueError("split fixture evidence cannot waive a proposed exclusion")
    for run in runs:
        topology = run.get("topology")
        if topology not in ("all-in-one", "split"):
            raise ValueError("split fixture evidence contains an unknown topology")
        prior = topology == "all-in-one"
        commit = proof["baseCommit"] if prior else proof["targetCommit"]
        ref = proof["previous"] if prior else proof["split"]
        if (run.get("phase") != 5 or run.get("commits") != {"knDev": commit}
                or run.get("distribution") != distribution
                or (run.get("list") or {}).get("sha256") != proof["listSha256"]
                or any((run.get("workflow") or {}).get(key) != value for key, value in ref.items())):
            raise ValueError(f"split fixture evidence contains a run outside the bound {topology} job")
        if (run.get("execution") or {}).get("status") != "sealed":
            raise ValueError("split fixture evidence requires sealed official receipts")
    if gate.get("passed"):
        def selection(run):
            return sorted(json.dumps([case.get(key) for key in ("suite", "id", "gate", "excluded", "later", "notGated")],
                                     sort_keys=True) for case in run.get("cases", []))
        for topology in ("all-in-one", "split"):
            pair = [run for run in runs if run.get("topology") == topology]
            if len(pair) != 2 or selection(pair[0]) != selection(pair[1]):
                raise ValueError(f"split fixture evidence needs identical case selections in the {topology} pair")
    return proof


def github_json(repo: str, path: str) -> dict:
    token = os.environ.get("GH_TOKEN", "")
    if not token:
        raise ValueError("GitHub token required to authorize split fixture evidence")
    request = urllib.request.Request(f"https://api.github.com/repos/{repo}/actions/{path}", headers={
        "Authorization": f"Bearer {token}", "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
    })
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)
    except (OSError, ValueError, urllib.error.URLError) as error:
        raise ValueError("GitHub evidence provenance lookup failed") from error


def authorize(root: Path, repo: str, previous: dict, split: dict, target: str, read=github_json) -> dict:
    """Authorize only an official completed predecessor with a successful all-in-one job and a failed split."""
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ValueError("invalid gate repository")
    run_ref(previous["runId"], previous["attempt"])
    run_ref(split["runId"], split["attempt"])
    if previous["runId"] == split["runId"]:
        raise ValueError("the previous and current gate run ids must differ")
    run_id = previous["runId"]
    attempt = previous["attempt"]
    run = read(repo, f"runs/{run_id}/attempts/{attempt}")
    base = run.get("head_sha")
    if (str(run.get("id")) != run_id or run.get("run_attempt") != attempt
            or run.get("path") != ".github/workflows/gate.yml" or run.get("event") != "workflow_dispatch"
            or run.get("status") != "completed" or run.get("conclusion") != "failure"
            or (run.get("repository") or {}).get("full_name") != repo
            or (run.get("head_repository") or {}).get("full_name") != repo):
        raise ValueError("previous evidence is not a completed failed official gate attempt in this repository")
    jobs = read(repo, f"runs/{run_id}/attempts/{attempt}/jobs?per_page=100")
    for name, conclusion in (("all-in-one", "success"), ("split", "failure")):
        matches = [job for job in jobs.get("jobs", []) if job.get("name") == name]
        if (len(matches) != 1 or matches[0].get("status") != "completed" or matches[0].get("conclusion") != conclusion
                or matches[0].get("head_sha") != base or matches[0].get("run_attempt") != attempt):
            raise ValueError(f"previous official gate attempt lacks the required {name} job result")
    artifacts = read(repo, f"runs/{run_id}/artifacts?per_page=100")
    name = f"p5-gate-{run_id}-{attempt}-all-in-one"
    matches = [artifact for artifact in artifacts.get("artifacts", []) if artifact.get("name") == name]
    if (len(matches) != 1 or matches[0].get("expired") is not False
            or str((matches[0].get("workflow_run") or {}).get("id")) != run_id
            or (matches[0].get("workflow_run") or {}).get("head_sha") != base):
        raise ValueError("previous official all-in-one artifact is unavailable or mismatched")
    proof = {**source_proof(root, base, target), "previous": previous, "split": split}
    verify_proof(root, proof)
    return proof


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("authorize", "verify"))
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--proof", type=Path)
    parser.add_argument("--prior")
    parser.add_argument("--target")
    parser.add_argument("--phase", default="")
    parser.add_argument("--runs", default="")
    parser.add_argument("--groups", default="")
    args = parser.parse_args()
    try:
        if args.command == "verify":
            if args.proof is None:
                raise ValueError("--proof required for verification")
            verify_proof(args.root, json.loads(args.proof.read_text()))
            return 0
        if (os.environ.get("GITHUB_EVENT_NAME") != "workflow_dispatch"
                or os.environ.get("GITHUB_REF") != "refs/heads/main" or args.phase != "5"
                or args.runs != "2" or args.groups or not args.prior or not args.target
                or not re.fullmatch(r"[1-9][0-9]*/[1-9][0-9]*", args.prior)):
            raise ValueError("split fixture reuse requires an explicit Phase 5 two-run ungrouped main dispatch with run/attempt and target commit")
        previous_id, previous_attempt = args.prior.split("/")
        previous = run_ref(previous_id, int(previous_attempt))
        split = run_ref(os.environ.get("GITHUB_RUN_ID", ""), int(os.environ.get("GITHUB_RUN_ATTEMPT", "0")))
        proof = authorize(args.root, os.environ.get("GITHUB_REPOSITORY", ""), previous, split, args.target)
        print(json.dumps(proof, separators=(",", ":")))
        return 0
    except (ValueError, OSError, TypeError, KeyError) as error:
        print(f"split fixture evidence: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
