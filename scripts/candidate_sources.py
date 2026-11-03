"""Exact-source graph inspection for p2/39. No registry or publication side effects.

This is a prerequisite for candidate-mode distribution validation, not a gate verdict.
Released distributions continue through distribution.discover's tag-only path.
"""

from __future__ import annotations

import json
import tomllib
from dataclasses import dataclass, field
from urllib.parse import parse_qsl, urlsplit

import distribution as d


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

    kn-* dependencies require full revs. The external fork may use a real release tag,
    resolved through Sources.peel, but still has one ref identity throughout the graph.
    Missing manifests/locks fail rather than creating an empty successful graph.
    """
    graph = Graph()
    pinned = {service["repo"]: service["commit"] for service in services.values()}
    declared: dict[str, set[tuple[str, str]]] = {}
    urls: dict[str, set[str]] = {}
    visited: set[tuple[str, str, str]] = set()
    locked: list[tuple[str, str, CargoIdentity]] = []
    cargo_declared: list[tuple[str, str, set[tuple[str, str, str]]]] = []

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
            first_party = dep.repo.split("/")[1].startswith("kn-")
            if dep.kind == "rev" and d.SHA.fullmatch(dep.ref):
                resolved = dep.ref
            elif not first_party and dep.kind == "tag":
                resolved = sources.peel(dep.repo, dep.ref)
            else:
                graph.problems.append(f"{dep.where}: {dep.repo} requires a full commit rev")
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

        cargo_paths = [path for path in paths if path.endswith("Cargo.toml")]
        if not cargo_paths:
            return
        locks = [path for path in files if path.endswith("Cargo.lock") and
                 (not prefix or path.startswith(prefix.rstrip("/") + "/"))]
        if not locks:
            graph.problems.append(f"{repo}@{commit}: missing Cargo.lock")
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
