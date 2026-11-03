"""Authoritative source CI metadata/log transport for candidate verification (p2/39)."""

import argparse
import concurrent.futures
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import candidate_ci
from candidate_registry import SafeRedirect
from distribution import HTTP_TIMEOUT, SHA, LiveSources, Problem


class Actions:
    def __init__(self, repo: str, token: str, *, opener=None):
        if not re.fullmatch(r"kelta-io/[a-z0-9][a-z0-9._-]*", repo):
            raise Problem("source CI requires a first-party repository")
        if not token:
            raise Problem("source CI requires an Actions-read credential")
        self.repo = repo
        self.token = token
        self.opener = opener or urllib.request.build_opener(SafeRedirect())

    def get(self, path: str, *, raw=False, binary=False):
        comparison = re.fullmatch(r"compare/[0-9a-f]{40}\.\.\.main", path)
        if not comparison and (not path.startswith("actions/") or ".." in path):
            raise Problem("source CI transport reads Actions metadata and exact main ancestry only")
        request = urllib.request.Request(f"https://api.github.com/repos/{self.repo}/{path}", headers={
            "Authorization": "Bearer " + self.token,
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
        })
        try:
            with self.opener.open(request, timeout=HTTP_TIMEOUT) as response:
                body = response.read(32 * 1024 * 1024 + 1)
        except urllib.error.HTTPError as error:
            error.close()
            raise Problem(f"{self.repo}: source CI API unavailable (HTTP {error.code}); Actions-read access is required") from None
        except OSError:
            raise Problem(f"{self.repo}: source CI API request failed") from None
        if len(body) > 32 * 1024 * 1024:
            raise Problem("source CI response exceeds its size limit")
        if binary:
            return body
        if raw:
            return body.decode("utf-8", errors="replace")
        try:
            return json.loads(body)
        except (ValueError, UnicodeDecodeError):
            raise Problem("source CI API returned invalid JSON") from None

    def pages(self, path: str, key: str):
        separator = "&" if "?" in path else "?"
        items = []
        for page in range(1, 101):
            doc = self.get(f"{path}{separator}per_page=100&page={page}")
            batch = doc.get(key)
            if not isinstance(batch, list):
                raise Problem(f"source CI API has no {key} list")
            items.extend(batch)
            if len(batch) < 100:
                return items
        raise Problem("source CI pagination exceeds its verification limit")

    def verify(self, commit: str, runtime_jobs: set[str], workflow: str = ".github/workflows/ci.yml"):
        if not SHA.fullmatch(commit):
            raise Problem("source CI requires a full commit")
        if not re.fullmatch(r"\.github/workflows/[A-Za-z0-9_-]+\.ya?ml", workflow):
            raise Problem("source CI workflow path is invalid")
        query = urllib.parse.urlencode({"head_sha": commit, "event": "push"})
        runs = self.pages("actions/runs?" + query, "workflow_runs")
        candidates = [run for run in runs if run.get("path", "").split("@", 1)[0] == workflow and
                      run.get("head_sha") == commit and run.get("head_branch") == "main" and
                      run.get("event") == "push" and run.get("status") == "completed" and run.get("conclusion") == "success"]
        candidates.sort(key=lambda run: (run.get("run_number", 0), run.get("run_attempt", 0)), reverse=True)
        failures = []
        for run in candidates:
            jobs = self.pages(f"actions/runs/{int(run['id'])}/jobs", "jobs")
            selected = [job for job in jobs if job.get("name") in runtime_jobs]
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                futures = {int(job["id"]): pool.submit(self.get, f"actions/jobs/{int(job['id'])}/logs", raw=True) for job in selected}
                logs = {job_id: future.result() for job_id, future in futures.items()}
            try:
                return candidate_ci.verify(run, jobs, logs, self.repo, commit, runtime_jobs)
            except Problem as error:
                failures.append(str(error))
        detail = "; ".join(failures) if failures else "no successful exact-commit main-push run"
        raise Problem(f"{self.repo}@{commit}: {detail}")

    def main_history(self, commit: str):
        """Prove the exact source remains an ancestor of trusted main, not just an old push.

        A formerly green main commit can disappear after a force push. Bind the proof
        to the actual comparison response rather than the historical run alone.
        """
        if not SHA.fullmatch(commit):
            raise Problem("main history requires a full commit")
        doc = self.get(f"compare/{commit}...main")
        base = (doc.get("base_commit") or {}).get("sha")
        merge_base = (doc.get("merge_base_commit") or {}).get("sha")
        status = doc.get("status")
        # GitHub compares base (candidate) to head (main): main must be ahead or identical.
        if base != commit or merge_base != commit or status not in ("ahead", "identical"):
            raise Problem(f"{self.repo}@{commit}: source is not reachable from current main")
        return {"repository": self.repo, "commit": commit, "ref": "refs/heads/main",
                "status": status, "merge_base": merge_base}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--runtime", choices=("rust", "typescript", "typescript-browser"), required=True)
    parser.add_argument("--workflow", default=".github/workflows/ci.yml")
    args = parser.parse_args()
    token = os.environ.get("KN_GATE_GH_TOKEN") or os.environ.get("GITHUB_TOKEN") or LiveSources(Path.cwd())._user_token()
    jobs = {"ci / Rust"} if args.runtime == "rust" else {"ci / TypeScript"}
    if args.runtime == "typescript-browser":
        jobs.add("ci / Browser")
    try:
        client = Actions(args.repo, token)
        history = client.main_history(args.commit)
        proof = client.verify(args.commit, jobs, args.workflow)
        proof["main_history"] = history
    except Problem as error:
        print(f"source-ci: {error}", file=sys.stderr)
        return 1
    print(json.dumps(proof, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
