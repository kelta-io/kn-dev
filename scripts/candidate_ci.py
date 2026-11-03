"""Bind trusted main-push CI to its actual runtime-test checkouts (p2/39).

PR head checks alone are insufficient: checkout normally uses the synthetic merge ref.
Transport must obtain the run, jobs and checkout logs from the authenticated GitHub API.
"""

import re

from distribution import SHA, Problem

CHECKOUT_LOG = re.compile(r"\[command\].*/git log -1 --format=%H$")
COMMIT_LINE = re.compile(r"(?:\d{4}-\d{2}-\d{2}T[^ ]+Z\s+)?([0-9a-f]{40})")


def checkouts(log: str) -> set[str]:
    lines = log.splitlines()
    found = set()
    for index, line in enumerate(lines):
        if CHECKOUT_LOG.search(line):
            match = COMMIT_LINE.fullmatch(lines[index + 1].strip()) if index + 1 < len(lines) else None
            if match is None:
                raise Problem("CI checkout did not record its actual full commit")
            found.add(match[1])
    return found


def verify(run: dict, jobs: list[dict], logs: dict[int, str], repo: str, commit: str,
           runtime_jobs: set[str]) -> dict:
    """Verify a completed main-push CI run and every requested runtime test checkout.

    The publisher separately checks current trusted-main reachability. This function
    neither infers proof from a PR status nor accepts a skipped test as source validation.
    """
    allowed = {"ci / Rust", "ci / TypeScript", "ci / Browser"}
    if not SHA.fullmatch(commit) or not runtime_jobs <= allowed or not runtime_jobs & {"ci / Rust", "ci / TypeScript"}:
        raise Problem("CI verification requires a full source commit and runtime jobs")
    if (run.get("repository", {}).get("full_name") != repo or
        run.get("head_repository", {}).get("full_name") != repo or
        run.get("event") != "push" or run.get("head_branch") != "main" or
        run.get("head_sha") != commit or run.get("status") != "completed" or
        run.get("conclusion") != "success"):
        raise Problem("candidate requires successful exact-commit trusted main-push CI")
    if any(job.get("status") != "completed" or job.get("conclusion") not in ("success", "skipped") for job in jobs):
        raise Problem("candidate CI still has unfinished or unsuccessful jobs")
    selected = []
    for name in sorted(runtime_jobs | {"ci / Quality Gate"}):
        matches = [job for job in jobs if job.get("name") == name]
        if len(matches) != 1 or matches[0].get("conclusion") != "success":
            raise Problem(f"candidate CI requires a successful {name} job")
        job = matches[0]
        if name in runtime_jobs:
            if checkouts(logs.get(job["id"], "")) != {commit}:
                raise Problem(f"{name}: actual checkout does not prove selected source {commit}")
            selected.append({"id": job["id"], "name": name, "checkoutCommit": commit})
    return {"repository": repo, "commit": commit, "runId": run["id"],
            "attempt": run["run_attempt"], "event": "push", "branch": "main", "jobs": selected}
