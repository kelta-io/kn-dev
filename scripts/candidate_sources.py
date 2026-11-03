"""Exact-source graph inspection for p2/39. No registry or publication side effects.

This is a prerequisite for candidate-mode distribution validation, not a gate verdict.
Released distributions continue through distribution.discover's tag-only path.
"""

from __future__ import annotations

import json
import re
import tomllib
from dataclasses import dataclass, field
from urllib.parse import parse_qsl, urlsplit

import yaml

import distribution as d

NPM_GIT = re.compile(r"github\.com[:/]+(kelta-io/[A-Za-z0-9._-]+?)(?:\.git)?#([^&()\s]+)(?:&path:([^()\s]+))?")


def npm_ref(value: str):
    return NPM_GIT.search(value.replace("github:kelta-io/", "github.com/kelta-io/"))


def npm_lock_problems(manifests: dict[str, str], lock: str, sources: d.Sources | None = None) -> list[str]:
    """Verify pnpm importer refs, resolved commits and subdirectories against manifests.

    Inspect nested peer/snapshot references too: checking only importer specifiers would
    miss a stale SDK source inside a UI or blocks peer graph.
    """
    problems = []
    expected: dict[tuple[str, str], tuple[str, str, str, str]] = {}
    declared_refs: dict[str, set[str]] = {}
    for path, text in manifests.items():
        doc = json.loads(text)
        importer = path.removesuffix("/package.json") if "/" in path else "."
        for section in ("dependencies", "devDependencies", "optionalDependencies"):
            for name, spec in (doc.get(section) or {}).items():
                match = npm_ref(spec) if isinstance(spec, str) else None
                if match:
                    repo, ref, subdir = match.groups()
                    commit = ref if d.SHA.fullmatch(ref) else (
                        sources.peel(repo, ref) if sources is not None and not ref.startswith("semver:") else None)
                    if not commit or not d.SHA.fullmatch(commit):
                        problems.append(f"{path}: {name} requires a full Git commit or an existing exact Git tag")
                        commit = ""
                    declared_refs.setdefault(repo, set()).add(ref)
                    expected[(importer, name)] = (repo, ref, subdir or "", commit)
    if not expected and not lock:
        return problems
    data = yaml.safe_load(lock) or {}
    if not isinstance(data, dict) or str(data.get("lockfileVersion")) != "9.0":
        return problems + ["pnpm-lock.yaml: expected a pnpm v9 lock with Git provenance"]
    commits: dict[str, set[str]] = {}
    wanted = {(repo, commit, subdir) for repo, _, subdir, commit in expected.values()}
    specifier_paths = {}
    for repo, commit, _ in wanted:
        commits.setdefault(repo, set()).add(commit)
    for (importer, name), (repo, ref, subdir, commit) in expected.items():
        dependencies = (data.get("importers") or {}).get(importer, {})
        entry = next((dependencies.get(section, {}).get(name) for section in
                      ("dependencies", "devDependencies", "optionalDependencies")
                      if name in dependencies.get(section, {})), {})
        for section in ("dependencies", "devDependencies", "optionalDependencies"):
            if name in dependencies.get(section, {}):
                specifier_paths[("importers", importer, section, name, "specifier")] = (repo, ref, subdir)
        for key in ("specifier", "version"):
            match = npm_ref(str(entry.get(key, "")))
            actual = (match[1], match[2], match[3] or "") if match else None
            identity = (repo, ref if key == "specifier" else commit, subdir)
            if actual != identity:
                problems.append(f"pnpm-lock.yaml: {importer}/{name} {key} differs from its manifest")
    resolved = set()
    for key, package in (data.get("packages") or {}).items():
        resolution = package.get("resolution") or {}
        repo = d._repo_of(str(resolution.get("repo", "")))
        if repo is not None:
            identity = (repo, str(resolution.get("commit", "")), resolution.get("path", ""))
            resolved.add(identity)
            if identity not in wanted or resolution.get("type") != "git":
                problems.append(f"pnpm-lock.yaml: unexpected Git package resolution {identity}")
            match = NPM_GIT.search(key)
            if not match or (match[1], match[2], match[3] or "") != identity:
                problems.append(f"pnpm-lock.yaml: package key disagrees with Git resolution {identity}")
    for identity in sorted(wanted - resolved):
        problems.append(f"pnpm-lock.yaml: missing Git package resolution {identity}")

    def scan(value, path=()):
        if isinstance(value, dict):
            for key, item in value.items():
                scan(key)
                scan(item, path + (key,))
        elif isinstance(value, list):
            for index, item in enumerate(value):
                scan(item, path + (index,))
        elif isinstance(value, str):
            for index, match in enumerate(NPM_GIT.finditer(value.replace("github:kelta-io/", "github.com/kelta-io/"))):
                identity = (match[1], match[2], match[3] or "")
                # Only a declared importer's first specifier ref may retain the exact tag.
                # Every resolved version/package/snapshot/nested peer remains full-SHA.
                if index == 0 and identity == specifier_paths.get(path):
                    continue
                if identity not in wanted or not d.SHA.fullmatch(match[2]):
                    problems.append(f"pnpm-lock.yaml: stale nested Git ref for {match[1]}: {match[2]}")

    scan(data)
    for repo, refs in declared_refs.items():
        if len(refs) != 1:
            problems.append(f"pnpm manifests: mixed Git references for {repo}: {sorted(refs)}")
    for repo, refs in commits.items():
        if len(refs) != 1:
            problems.append(f"pnpm manifests: mixed Git commits for {repo}: {sorted(refs)}")
    return problems


@dataclass(frozen=True, order=True)
class CargoIdentity:
    repo: str
    url: str
    kind: str
    ref: str
    commit: str


def cargo_identity(source: str) -> CargoIdentity | None:
    """Read Cargo's complete Git SourceID; reject malformed first-party identities.

    Keep transport/ref kind: a tag and rev resolving to one SHA are different identities.
    Cargo's git+ wrapper and trailing .git are spelling differences only.
    """
    if not source.startswith("git+"):
        return None
    parsed = urlsplit(source[4:])
    repo = d._repo_of(source)
    if repo is None:
        return None
    if parsed.hostname != "github.com" or parsed.path.removesuffix(".git").strip("/") != repo:
        raise d.Problem(f"{repo}: invalid Git repository URL")
    query = parse_qsl(parsed.query, keep_blank_values=True)
    if len(query) != 1 or query[0][0] not in ("tag", "rev", "branch") or not query[0][1]:
        raise d.Problem(f"{repo}: Git SourceID must declare exactly one tag, rev or branch")
    if not d.SHA.fullmatch(parsed.fragment):
        raise d.Problem(f"{repo}: Git SourceID has no full locked commit")
    url = parsed._replace(query="", fragment="").geturl().removesuffix(".git")
    return CargoIdentity(repo, url, query[0][0], query[0][1], parsed.fragment)


def lock_identities(text: str) -> set[CargoIdentity]:
    return {
        identity
        for package in tomllib.loads(text).get("package", [])
        if (identity := cargo_identity(package.get("source", ""))) is not None
    }


def metadata_identities(text: str) -> set[CargoIdentity]:
    """All crates, including renamed crates, from cargo metadata --locked output."""
    return {
        identity
        for package in json.loads(text)["packages"]
        if (identity := cargo_identity(package.get("source") or "")) is not None
    }


def metadata_problems(lock: str, metadata: str) -> list[str]:
    """Bind an actual locked cargo metadata result to that consumer's Cargo.lock.

    The caller must run `cargo metadata --locked --all-features`; package names/counts
    are deliberately irrelevant, so a renamed or newly added SDK crate is covered.
    """
    expected = lock_identities(lock)
    actual = metadata_identities(metadata)
    problems = []
    for identity in sorted(actual - expected):
        problems.append(f"cargo metadata source absent from Cargo.lock: {identity}")
    for identity in sorted(expected - actual):
        problems.append(f"Cargo.lock source absent from cargo metadata: {identity}")
    return problems


@dataclass
class Graph:
    libraries: dict[str, dict] = field(default_factory=dict)
    identities: dict[str, set[CargoIdentity]] = field(default_factory=dict)
    problems: list[str] = field(default_factory=list)


def inspect(services: dict[str, dict], sources: d.Sources) -> Graph:
    """Discover every Git library recursively and inspect every Cargo lock in that closure.

    Dependencies require full revs or existing exact Git tags resolved through Sources.peel,
    with one ref identity throughout the graph (a tag and rev remain different SourceIDs).
    Services and kn-* libraries require their own locks. An external library may
    omit its development lock only when consuming locks pin its exact source and
    contain its declared kelta-io Git dependency closure. Every present lock is inspected.
    """
    graph = Graph()
    pinned = {service["repo"]: service["commit"] for service in services.values()}
    declared: dict[str, set[tuple[str, str]]] = {}
    urls: dict[str, set[str]] = {}
    visited: set[tuple[str, str, str]] = set()
    locked: list[tuple[str, str, CargoIdentity]] = []
    cargo_declared: list[tuple[str, str, set[tuple[str, str, str]]]] = []
    unlocked_external: set[tuple[str, str]] = set()
    service_repos = {service["repo"] for service in services.values()}

    def visit(repo: str, commit: str, prefix: str = "") -> None:
        key = (repo, commit, prefix)
        if key in visited:
            return
        visited.add(key)
        files = sources.files(repo, commit)
        paths = d._manifest_paths(files, prefix)
        if not paths:
            graph.problems.append(f"{repo}@{commit}: no build manifests at {prefix or '.'}")
            return
        dependencies = d.manifest_deps(sources, repo, commit, commit, prefix)
        for dep in dependencies:
            # A Git self-dependency is still a second source, unlike an ordinary path dep.
            declared.setdefault(dep.repo, set()).add((dep.kind, dep.ref))
            if dep.url:
                urls.setdefault(dep.repo, set()).add(dep.url.removesuffix(".git"))
            if dep.kind == "rev" and d.SHA.fullmatch(dep.ref):
                resolved = dep.ref
            elif dep.kind == "tag":
                resolved = sources.peel(dep.repo, dep.ref)
            else:
                graph.problems.append(f"{dep.where}: {dep.repo} requires a full commit rev or existing exact Git tag")
                continue
            if not resolved or not d.SHA.fullmatch(resolved):
                graph.problems.append(f"{dep.where}: cannot resolve {dep.repo} {dep.ref}")
                continue
            previous = pinned.setdefault(dep.repo, resolved)
            if previous != resolved:
                graph.problems.append(f"{dep.where}: {dep.repo} resolves to {resolved}, expected {previous}")
                continue
            if dep.repo not in {s["repo"] for s in services.values()}:
                entry = {"repo": dep.repo, "commit": resolved}
                if dep.kind == "tag":
                    entry["tag"] = dep.ref
                graph.libraries[dep.repo.split("/")[1]] = entry
            visit(dep.repo, resolved)

        npm_manifests = {
            path.removeprefix(prefix.rstrip("/") + "/") if prefix else path:
            sources.read(repo, commit, path) or "{}"
            for path in paths if path.endswith("package.json")
        }
        lock_path = (prefix.rstrip("/") + "/" if prefix else "") + "pnpm-lock.yaml"
        for problem in npm_lock_problems(npm_manifests, sources.read(repo, commit, lock_path) or "", sources):
            graph.problems.append(f"{repo}@{commit}: {problem}")

        cargo_paths = [path for path in paths if path.endswith("Cargo.toml")]
        if not cargo_paths:
            return
        locks = [path for path in files if path.endswith("Cargo.lock") and
                 (not prefix or path.startswith(prefix.rstrip("/") + "/"))]
        if not locks:
            if repo in service_repos or repo.split("/")[1].startswith("kn-"):
                graph.problems.append(f"{repo}@{commit}: missing Cargo.lock")
            else:
                unlocked_external.add((repo, commit))
        for path in locks:
            try:
                identities = lock_identities(sources.read(repo, commit, path) or "")
            except (d.Problem, tomllib.TOMLDecodeError) as error:
                graph.problems.append(f"{repo}:{path}: {error}")
                continue
            for identity in identities:
                graph.identities.setdefault(identity.repo, set()).add(identity)
                locked.append((repo, path, identity))
        cargo_declared.append((repo, commit, {
            (dep.repo, dep.kind, dep.ref) for dep in dependencies if dep.where.endswith("Cargo.toml")
        }))

    for service in services.values():
        if not d.SHA.fullmatch(service["commit"]):
            graph.problems.append(f"{service['repo']}: source must be a full commit")
            continue
        visit(service["repo"], service["commit"], service.get("path", ""))
    # Resolve the entire closure before judging locks: a transitive manifest may be
    # discovered through a later service. Traversal order must not change the verdict.
    for repo, path, identity in locked:
        if pinned.get(identity.repo) != identity.commit:
            graph.problems.append(f"{repo}:{path}: {identity.repo} locks {identity.commit}, expected {pinned.get(identity.repo)}")
        if (identity.kind, identity.ref) not in declared.get(identity.repo, set()):
            graph.problems.append(f"{repo}:{path}: {identity.repo} lock ref is absent from manifests")
        if identity.url not in urls.get(identity.repo, set()):
            graph.problems.append(f"{repo}:{path}: {identity.repo} lock URL differs from its manifests")
    for repo, commit, dependencies in cargo_declared:
        if (repo, commit) in unlocked_external:
            # The lock belongs to the consuming workspace, not the external library's
            # development tree. Require each actual consuming lock independently;
            # an unrelated workspace's transitive entry cannot supply missing pins.
            consumers = {(owner, path) for owner, path, identity in locked
                         if identity.repo == repo and identity.commit == commit}
            if not consumers:
                graph.problems.append(f"{repo}@{commit}: external library lacks a consuming Cargo.lock source pin")
            for owner, path in sorted(consumers):
                present = {(i.repo, i.kind, i.ref) for origin, lock_path, i in locked
                           if (origin, lock_path) == (owner, path)}
                for dependency in sorted(dependencies - present):
                    graph.problems.append(f"{repo}@{commit}: declared Git dependency {dependency} is absent from consuming Cargo.lock {owner}:{path}")
        else:
            present = {(i.repo, i.kind, i.ref) for owner, _, i in locked if owner == repo}
            for dependency in sorted(dependencies - present):
                graph.problems.append(f"{repo}@{commit}: declared Git dependency {dependency} is absent from Cargo.lock")
    for repo, refs in declared.items():
        if len(refs) != 1:
            graph.problems.append(f"{repo}: mixed manifest identities {sorted(refs)}")
    for repo, declared_urls in urls.items():
        if len(declared_urls) != 1:
            graph.problems.append(f"{repo}: mixed manifest repository URLs {sorted(declared_urls)}")
    for repo, identities in graph.identities.items():
        if len(identities) != 1:
            graph.problems.append(f"{repo}: mixed Cargo SourceIDs {sorted(identities)}")
    return graph
