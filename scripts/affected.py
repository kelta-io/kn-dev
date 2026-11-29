#!/usr/bin/env python3
"""The affected set of a change (spec ops/monorepo D7.1).

  python3 scripts/affected.py --base <rev> [--head <rev>] [--github-output <file>] [--json]

Input: the changed paths (`git diff --name-only <merge-base>..<head>`), the Cargo workspace and
the pnpm workspace (read from their manifests, so the job needs no toolchain), and
monorepo/affects.toml.

Output: the packages that own a changed file plus all their reverse dependencies, as Rust `-p`
arguments grouped into test shards, pnpm `--filter` arguments, flags for the other jobs, and the
images to rebuild with the reason each other image is not rebuilt.

Fail-safe: no usable base, a failure of this script, or a change to a root build input means
"everything".
"""
from __future__ import annotations

import argparse
import fnmatch
import functools
import glob
import json
import os
import re
import subprocess
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")
JOBS = ("guards", "protocol", "acceptance", "tooling", "stand-in", "clock", "wasm-guests", "renderer", "apple", "ui-core-wasm")


# --- globs ----------------------------------------------------------------------------------
@functools.lru_cache(maxsize=None)
def glob_re(pattern: str) -> re.Pattern:
    out, i = "", 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out += "(?:.*/)?"
            i += 3
        elif pattern.startswith("**", i):
            out += ".*"
            i += 2
        elif pattern[i] == "*":
            out += "[^/]*"
            i += 1
        elif pattern[i] == "?":
            out += "[^/]"
            i += 1
        else:
            out += re.escape(pattern[i])
            i += 1
    return re.compile(out + r"\Z")


def matches(path: str, patterns: list[str]) -> bool:
    return any(glob_re(p).match(path) for p in patterns)


# --- workspaces -----------------------------------------------------------------------------
@dataclass
class Package:
    name: str
    kind: str  # rust | pnpm
    dir: str  # repo-relative, no trailing slash
    deps: set[str] = field(default_factory=set)
    scripts: set[str] = field(default_factory=set)


def rust_packages(root: Path) -> dict[str, Package]:
    ws = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    exclude = {str((root / e).resolve()) for e in ws.get("exclude", [])}
    pkgs: dict[str, Package] = {}
    for pattern in ws.get("members", []):
        for d in sorted(glob.glob(str(root / pattern))):
            if str(Path(d).resolve()) in exclude or not (Path(d) / "Cargo.toml").exists():
                continue
            doc = tomllib.loads((Path(d) / "Cargo.toml").read_text())
            name = doc["package"]["name"]
            deps = set()
            tables = [doc.get(t, {}) for t in DEP_TABLES]
            for tgt in doc.get("target", {}).values():
                tables += [tgt.get(t, {}) for t in DEP_TABLES]
            for t in tables:
                for key, spec in t.items():
                    deps.add(spec.get("package", key) if isinstance(spec, dict) else key)
            pkgs[name] = Package(name, "rust", os.path.relpath(d, root), deps)
    for p in pkgs.values():
        p.deps &= set(pkgs)
    return pkgs


def pnpm_globs(root: Path) -> list[str]:
    f = root / "pnpm-workspace.yaml"
    if not f.exists():
        return []
    text = f.read_text()
    m = re.search(r"^packages:\s*\[(.*?)\]", text, re.M | re.S)
    if m:
        return [x.strip().strip("'\"") for x in m.group(1).split(",") if x.strip()]
    out, inside = [], False
    for line in text.splitlines():
        if re.match(r"^packages:\s*$", line):
            inside = True
        elif inside and (m := re.match(r"^\s+-\s*(.+?)\s*$", line)):
            out.append(m.group(1).strip("'\""))
        elif inside and line and not line.startswith((" ", "#")):
            inside = False
    return out


def pnpm_packages(root: Path) -> dict[str, Package]:
    pkgs: dict[str, Package] = {}
    for pattern in pnpm_globs(root):
        if pattern.startswith("!"):
            continue
        for d in sorted(glob.glob(str(root / pattern))):
            pj = Path(d) / "package.json"
            if not pj.exists():
                continue
            doc = json.loads(pj.read_text())
            name = doc.get("name") or os.path.relpath(d, root)
            deps = set()
            for t in ("dependencies", "devDependencies", "peerDependencies", "optionalDependencies"):
                deps |= set(doc.get(t, {}))
            pkgs[name] = Package(name, "pnpm", os.path.relpath(d, root), deps, set(doc.get("scripts", {})))
    for p in pkgs.values():
        p.deps &= set(pkgs)
    return pkgs


# --- the computation ------------------------------------------------------------------------
@dataclass
class Result:
    everything: bool = False
    why: list[str] = field(default_factory=list)
    rust: set[str] = field(default_factory=set)
    pnpm: set[str] = field(default_factory=set)
    jobs: set[str] = field(default_factory=set)
    images: dict[str, str] = field(default_factory=dict)  # image -> rebuild reason
    kept: dict[str, str] = field(default_factory=dict)  # image -> why it is not rebuilt


def symlinks(root: Path) -> list[tuple[str, str]]:
    """(link, target) for each path in monorepo/symlinks.txt, both repo-relative."""
    f = root / "monorepo" / "symlinks.txt"
    out = []
    if f.exists():
        for line in f.read_text().splitlines():
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            link = root / line
            if link.is_symlink():
                target = os.path.normpath(os.path.join(os.path.dirname(line), os.readlink(link)))
                out.append((line, target))
    return out


def owner(path: str, pkgs: list[Package]) -> Package | None:
    best = None
    for p in pkgs:
        if p.dir == "." or path == p.dir or path.startswith(p.dir + "/"):
            if best is None or len(p.dir) > len(best.dir):
                best = p
    return best


def reverse_closure(start: set[str], pkgs: dict[str, Package]) -> set[str]:
    rdeps: dict[str, set[str]] = {n: set() for n in pkgs}
    for p in pkgs.values():
        for d in p.deps:
            rdeps[d].add(p.name)
    out, todo = set(start), list(start)
    while todo:
        for r in rdeps.get(todo.pop(), ()):
            if r not in out:
                out.add(r)
                todo.append(r)
    return out


def load(root: Path = ROOT) -> tuple[dict, dict[str, Package], dict[str, Package], list[tuple[str, str]]]:
    """The inputs compute() reads: affects.toml, both workspaces and the symlinks."""
    cfg = tomllib.loads((root / "monorepo" / "affects.toml").read_text())
    return cfg, rust_packages(root), pnpm_packages(root), symlinks(root)


def compute(changed: list[str], root: Path = ROOT, ctx: tuple | None = None) -> Result:
    cfg, rust, pnpm, links = ctx or load(root)
    res = Result()
    res.jobs.add("guards")
    expanded = list(changed)
    for path in changed:
        for link, target in links:
            if path == target or path.startswith(target + "/"):
                expanded.append(link + path[len(target):])
    areas = {g["area"] for g in cfg["groups"].values()} | {p.dir.split("/")[0] for p in pnpm.values()}
    image_paths: dict[str, list[str]] = {}
    for path in expanded:
        if matches(path, cfg["everything"]["paths"]):
            res.everything = True
            res.why.append(f"{path}: a root build input")
            continue
        if matches(path, cfg["nothing"]["paths"]):
            continue
        for name, img in cfg["images"].items():
            df = img["dockerfile"]
            if path in (df, df + ".dockerignore"):
                image_paths.setdefault(name, []).append(path)
        hit = False
        for rule in cfg.get("path", []):
            if matches(path, rule["glob"]):
                hit = True
                res.rust |= set(rule.get("rust", []))
                res.pnpm |= set(rule.get("pnpm", []))
                res.jobs |= set(rule.get("jobs", []))
                for i in rule.get("images", []):
                    image_paths.setdefault(i, []).append(path)
                break
        r = owner(path, list(rust.values()))
        n = owner(path, list(pnpm.values()))
        if r and (not n or len(r.dir) >= len(n.dir)):
            res.rust.add(r.name)
            continue
        if n:
            res.pnpm.add(n.name)
            continue
        if hit:
            continue
        top = path.split("/")[0]
        if top in areas:
            # Fail-safe: an unmapped file in an area affects all of its packages.
            res.rust |= {p.name for p in rust.values() if p.dir.split("/")[0] == top}
            res.pnpm |= {p.name for p in pnpm.values() if p.dir.split("/")[0] == top}
            res.why.append(f"{path}: unmapped file in {top}/, all of {top} runs")
        elif "/" not in path or top in (".github",):
            res.everything = True
            res.why.append(f"{path}: unmapped root path")
    if res.everything:
        res.rust = set(rust)
        res.pnpm = set(pnpm)
        res.jobs |= set(JOBS)
    else:
        res.rust = reverse_closure(res.rust, rust)
        res.pnpm = reverse_closure(res.pnpm, pnpm)
    if any(rust[p].dir.startswith("kn-sdk-rust/") for p in res.rust):
        res.jobs.add("sdk")
    for name, img in cfg["images"].items():
        if res.everything:
            res.images[name] = "everything runs"
        elif img.get("rust") in res.rust:
            res.images[name] = f"package {img['rust']} is affected"
        elif img.get("pnpm") in res.pnpm:
            res.images[name] = f"package {img['pnpm']} is affected"
        elif name in image_paths:
            res.images[name] = f"inputs changed: {', '.join(sorted(set(image_paths[name])))}"
        else:
            res.kept[name] = "no input changed"
    res._rust_pkgs = rust  # type: ignore[attr-defined]
    res._pnpm_pkgs = pnpm  # type: ignore[attr-defined]
    res._cfg = cfg  # type: ignore[attr-defined]
    return res


def shards(res: Result) -> list[dict]:
    """One entry per affected group, split into its partitions (spec D7.2)."""
    cfg, rust = res._cfg, res._rust_pkgs  # type: ignore[attr-defined]
    out = []
    for group, g in cfg["groups"].items():
        members = sorted(p for p in res.rust if rust[p].dir == g["area"] or rust[p].dir.startswith(g["area"] + "/"))
        if not members:
            continue
        n = g.get("partitions", 1)
        for k in range(1, n + 1):
            out.append({
                "group": group,
                "name": group if n == 1 else f"{group} {k}/{n}",
                "packages": " ".join(f"-p {m}" for m in members),
                # The shard's tests in the one test archive (Rust build).
                "filter": " | ".join(f"package({m})" for m in members),
                "partition": f"hash:{k}/{n}" if n > 1 else "",
                "postgres": bool(g.get("postgres")),
                "nats": bool(g.get("nats")),
                "fast_profile": g.get("fast_profile", "") if k == 1 else "",
                # The group has trybuild compile-fail tests, which build offline (cargo fetch first).
                "fetch_sources": bool(g.get("fetch_sources")),
            })
    return out


# --- pass markers (spec ops/monorepo D7.6) ---------------------------------------------------
# A unit (a Rust shard, Rust lint, TypeScript, Browser) that passed writes a marker named by the
# hash of its inputs: every tracked file whose change would make compute() select one of the
# unit's packages (so the packages, their workspace dependencies, the protocol files they read
# through links or [[path]] rules, and every root build input: Cargo.lock, rust-toolchain.toml,
# .github/**, …), plus the unit's own definition. A run that may skip (a main push, the nightly)
# drops a unit whose marker exists.
def tracked(root: Path = ROOT) -> list[tuple[str, str]]:
    """(path, blob id) of every tracked file at the index (HEAD in a CI checkout)."""
    out = subprocess.run(["git", "-C", str(root), "ls-files", "-s", "-z"], check=True, capture_output=True).stdout
    files = []
    for entry in out.decode().split("\0"):
        if entry:
            meta, path = entry.split("\t", 1)
            files.append((path, meta.split()[1]))
    return files


def input_keys(units: dict[str, dict], root: Path = ROOT, prefix: str = "") -> dict[str, str]:
    """units: name -> {"rust": [...], "pnpm": [...], "def": <anything JSON>} -> name -> key."""
    import hashlib

    ctx = load(root)
    files = tracked(root)
    digests = {n: hashlib.sha256(json.dumps(u, sort_keys=True).encode()) for n, u in units.items()}
    wanted = {n: (set(u.get("rust", [])), set(u.get("pnpm", []))) for n, u in units.items()}
    for path, blob in files:
        hit = compute([path], root, ctx)
        for n, (r, p) in wanted.items():
            if hit.everything or (r & hit.rust) or (p & hit.pnpm):
                digests[n].update(f"{path}\0{blob}\n".encode())
    return {n: f"{prefix}{n}-{d.hexdigest()[:40]}" for n, d in digests.items()}


def changed_paths(base: str, head: str, root: Path = ROOT) -> list[str] | None:
    def git(*args: str) -> str:
        return subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True, text=True).stdout

    try:
        git("cat-file", "-e", f"{base}^{{commit}}")
        mb = git("merge-base", base, head).strip()
        return [line for line in git("diff", "--name-only", "--no-renames", mb, head).splitlines() if line]
    except subprocess.CalledProcessError:
        return None


def outputs(res: Result, passed: set[str] | None = None, root: Path = ROOT, prefix: str = "") -> dict[str, str]:
    """passed: marker keys that exist; None: markers are not computed (tests, local runs)."""
    pnpm = res._pnpm_pkgs  # type: ignore[attr-defined]
    matrix = shards(res)
    browser = sorted(p for p in res.pnpm if "test:browser" in pnpm[p].scripts)
    keys: dict[str, str] = {}
    run = {"rust-lint": bool(res.rust), "typescript": bool(res.pnpm), "browser": bool(browser)}
    if passed is not None:
        units: dict[str, dict] = {
            "rust-lint": {"rust": sorted(res.rust), "def": "clippy --all-targets -D warnings"},
            "typescript": {"pnpm": sorted(res.pnpm), "def": "typecheck test build"},
            "browser": {"pnpm": browser, "def": "test:browser"},
        }
        for e in matrix:
            members = [x.removeprefix("-p ") for x in e["packages"].split(" -p ")]
            units["rust-" + re.sub(r"[^a-z0-9]+", "-", e["name"])] = {"rust": members, "def": e}
        keys = input_keys({n: u for n, u in units.items() if u.get("rust") or u.get("pnpm")}, root, prefix)
        for e in matrix:
            e["key"] = keys["rust-" + re.sub(r"[^a-z0-9]+", "-", e["name"])]
        skipped = [e["name"] for e in matrix if e["key"] in passed]
        for name in skipped:
            print(f"{name}: passed at these inputs ({next(e['key'] for e in matrix if e['name'] == name)}), skipped", file=sys.stderr)
        matrix = [e for e in matrix if e["key"] not in passed]
        for unit in run:
            if run[unit] and keys.get(unit) in passed:
                print(f"{unit}: passed at these inputs ({keys[unit]}), skipped", file=sys.stderr)
                run[unit] = False
    else:
        for e in matrix:
            e["key"] = ""
    tested = sorted({m for e in matrix for m in e["packages"].replace("-p ", "").split()})
    return {
        "everything": str(res.everything).lower(),
        "rust": str(bool(res.rust)).lower(),
        "rust_packages": " ".join(f"-p {p}" for p in sorted(res.rust)),
        "rust_matrix": json.dumps({"include": matrix}),
        # The packages the remaining shards test: Rust build archives exactly these.
        "rust_tests": str(bool(matrix)).lower(),
        "rust_test_packages": " ".join(f"-p {p}" for p in tested),
        "run_rust_lint": str(run["rust-lint"]).lower(),
        "run_typescript": str(run["typescript"]).lower(),
        "run_browser": str(run["browser"]).lower(),
        "key_rust_lint": keys.get("rust-lint", ""),
        "key_typescript": keys.get("typescript", ""),
        "key_browser": keys.get("browser", ""),
        "pnpm": str(bool(res.pnpm)).lower(),
        "pnpm_filters": " ".join(f"--filter {p}" for p in sorted(res.pnpm)),
        "browser": str(bool(browser)).lower(),
        "browser_filters": " ".join(f"--filter {p}" for p in browser),
        **{f"job_{j.replace('-', '_')}": str(j in res.jobs).lower() for j in (*JOBS, "sdk")},
        "images": json.dumps(sorted(res.images)),
        "images_matrix": json.dumps({"include": [{"image": i, **res._cfg["images"][i]} for i in sorted(res.images)]}),  # type: ignore[attr-defined]
        "images_kept": json.dumps(res.kept, sort_keys=True),
    }


def everything_outputs(passed: set[str] | None = None, prefix: str = "") -> dict[str, str]:
    return outputs(compute(["Cargo.lock"]), passed, prefix=prefix)


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="")
    ap.add_argument("--head", default="HEAD")
    ap.add_argument("--paths", nargs="*", help="changed paths (instead of --base)")
    ap.add_argument("--github-output", default="")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--markers", action="store_true", help="compute each unit's input key")
    ap.add_argument("--passed", default="", help="file of marker keys that exist: those units are skipped")
    ap.add_argument("--key-prefix", default="", help="namespace of the keys (the nightly's: nightly-)")
    a = ap.parse_args(argv)
    passed: set[str] | None = None
    if a.markers or a.passed:
        passed = set(Path(a.passed).read_text().split()) if a.passed else set()
    try:
        changed = a.paths if a.paths is not None else (changed_paths(a.base, a.head) if a.base else None)
        if changed is None:
            print("No usable base commit: everything runs.", file=sys.stderr)
            out = everything_outputs(passed, a.key_prefix)
        else:
            res = compute(changed)
            for w in res.why:
                print(w, file=sys.stderr)
            out = outputs(res, passed, prefix=a.key_prefix)
    except Exception as e:  # noqa: BLE001 - fail-safe by design (D7.1)
        print(f"affected.py failed ({e!r}): everything runs, nothing is skipped.", file=sys.stderr)
        out = everything_outputs(None)
    if a.github_output:
        with open(a.github_output, "a") as f:
            for k, v in out.items():
                f.write(f"{k}={v}\n")
    if a.json or not a.github_output:
        print(json.dumps(out, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
