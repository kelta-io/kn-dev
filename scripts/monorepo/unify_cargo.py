#!/usr/bin/env python3
"""Folds the imported Rust workspaces into one root Cargo workspace (spec ops/monorepo D4, step 6a).

Run from the repo root after import.sh. It is replayable: the freeze runs it again on the
imported tree instead of replaying a hand-made diff.

- Root Cargo.toml: members, excludes, [workspace.package], the union of [workspace.lints], one
  [workspace.dependencies], every [profile.*] and the Pingora [patch.crates-io].
- Internal crates (every workspace member) become path dependencies; no kelta-io git source but
  Pingora remains.
- A third-party dependency the areas declare alike stays as it was. When the areas differ in
  features or default-features, the root entry keeps the newest version (and default-features =
  false when any area had it) and each inheriting member gets its area's features back, plus
  "default" where its area had the defaults, so every crate keeps the features it had.
- Semver-incompatible versions: the newest stays the root entry; members of an area that pinned
  another one get that area's spec inline. Every such pair is printed (the PR lists them).
- Each area's root Cargo.toml (kn/'s [workspace], [patch], [profile]), Cargo.lock,
  rust-toolchain.toml and .cargo/config.toml go; one of each lives at the root.
- Versions: service crates inherit 0.0.0; the module SDK crates (kn-sdk-rust/crates/*) carry the
  SDK's version explicitly (D9). Licenses the areas declared (MIT) are written per crate.

Usage: python3 scripts/monorepo/unify_cargo.py [--check]
"""
from __future__ import annotations

import glob
import json
import os
import re
import sys
import tomllib
from pathlib import Path

import tomlkit

AREAS = ["kn-sdk-rust", "kn-core", "kn-identity", "kn-edge", "kn-notify"]
SDK = "kn-sdk-rust"
# Their own workspaces: built for wasm32 or a separate engine build, each with its own lock.
EXCLUDE = [
    "spikes",
    "gate0",
    "kn-sdk-rust/crates/kn-js-engine",
    "kn-core/crates/core-wasm/tests/guest",
]
DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")
REPOSITORY = "https://github.com/kelta-io/kn-dev"

root = Path.cwd()
notes: list[str] = []


def load(p: Path) -> dict:
    return tomllib.loads(p.read_text())


def norm(spec) -> dict:
    return {"version": spec} if isinstance(spec, str) else dict(spec)


def vkey(v: str):
    v = v.lstrip("=^~ ")
    parts = []
    for x in re.split(r"[.+-]", v)[:3]:
        parts.append(int(x) if x.isdigit() else 0)
    while len(parts) < 3:
        parts.append(0)
    return tuple(parts)


def compat(v: str) -> tuple:
    """The caret-compatibility class of a requirement: 1.x, 0.26, 0.0.3."""
    a, b, c = vkey(v)
    if a:
        return (a,)
    if b:
        return (0, b)
    return (0, 0, c)


def members_of(area: str, ws: dict) -> list[Path]:
    out = []
    for pat in ws.get("members", []):
        for d in sorted(glob.glob(str(root / area / pat))):
            if (Path(d) / "Cargo.toml").exists():
                out.append(Path(d))
    excl = [str((root / area / e).resolve()) for e in ws.get("exclude", [])]
    return [m for m in out if str(m.resolve()) not in excl]


# --- read the areas -------------------------------------------------------------------------
area_ws: dict[str, dict] = {}
members: dict[str, list[Path]] = {}
pkg_dir: dict[str, Path] = {}  # package name -> dir
for area in AREAS:
    doc = load(root / area / "Cargo.toml")
    area_ws[area] = doc
    members[area] = members_of(area, doc["workspace"])
kn_doc = load(root / "kn" / "Cargo.toml")
area_ws["kn"] = kn_doc
members["kn"] = [root / "kn"]
for area, ms in members.items():
    for m in ms:
        name = load(m / "Cargo.toml")["package"]["name"]
        if name in pkg_dir:
            sys.exit(f"duplicate package name {name}: {pkg_dir[name]} and {m}")
        pkg_dir[name] = m

def rel(p: Path) -> str:
    return os.path.relpath(p, root)

# Each area's view of each dependency: its [workspace.dependencies] entry, or (kn/) the direct one.
area_deps: dict[str, dict[str, dict]] = {}
for area in AREAS:
    area_deps[area] = {k: norm(v) for k, v in area_ws[area]["workspace"].get("dependencies", {}).items()}
kn_direct: dict[str, dict] = {}
for t in DEP_TABLES:
    for k, v in kn_doc.get(t, {}).items():
        s = norm(v)
        if k in pkg_dir or "git" in s:
            kn_direct.setdefault(k, s)
area_deps["kn"] = kn_direct

# --- the root dependency table --------------------------------------------------------------
root_deps: dict[str, dict] = {}
# (area, dep) -> extra keys a member must add next to `workspace = true`, or a full inline spec.
member_fix: dict[tuple[str, str], dict] = {}
inline: dict[tuple[str, str], dict] = {}

names = sorted({n for d in area_deps.values() for n in d})
for name in names:
    views = {a: d[name] for a, d in area_deps.items() if name in d}
    if name in pkg_dir:
        base = {"path": rel(pkg_dir[name])}
        for a, s in views.items():
            extra = {}
            if s.get("features"):
                extra["features"] = list(s["features"])
            if s.get("default-features") is False:
                base["default-features"] = False
            member_fix[(a, name)] = extra
        if base.get("default-features") is False:
            for a, s in views.items():
                if s.get("default-features", True):
                    member_fix[(a, name)].setdefault("features", []).append("default")
        root_deps[name] = base
        continue
    if any("git" in s for s in views.values()):
        sys.exit(f"{name}: unexpected git dependency {views}")
    # Third party.
    classes: dict[tuple, list[str]] = {}
    for a, s in views.items():
        classes.setdefault(compat(s.get("version", "*")), []).append(a)
    newest = max(views.values(), key=lambda s: vkey(s.get("version", "0")))
    main_class = compat(newest.get("version", "*"))
    main_areas = classes[main_class]
    for cls, areas in classes.items():
        if cls != main_class:
            for a in areas:
                inline[(a, name)] = views[a]
            notes.append(
                f"semver-incompatible: {name} {views[areas[0]].get('version')} ({', '.join(areas)}) "
                f"kept beside {newest.get('version')} ({', '.join(main_areas)}); owner: {', '.join(areas)}"
            )
    mv = {a: views[a] for a in main_areas}

    def shape(s: dict) -> dict:
        return {k: v for k, v in s.items() if k != "version"}

    shapes = [shape(s) for s in mv.values()]
    # The newest; an exact pin (`=x`) wins a tie, since it is the stricter requirement.
    version = max((s.get("version", "*") for s in mv.values()), key=lambda v: (vkey(v), v.startswith("=")))
    exact = {s["version"] for s in mv.values() if s.get("version", "").startswith("=")}
    if exact and version not in exact:
        notes.append(f"exact pin {exact} of {name} raised to {version}: check its owner")
    if all(json.dumps(x, sort_keys=True) == json.dumps(shapes[0], sort_keys=True) for x in shapes):
        root_deps[name] = {**shapes[0], "version": version}
        continue
    entry = {"version": version}
    for k in ("package",):
        vals = {s.get(k) for s in mv.values()}
        if len(vals) > 1:
            sys.exit(f"{name}: areas disagree on {k}: {vals}")
        if vals != {None}:
            entry[k] = vals.pop()
    any_off = any(s.get("default-features") is False for s in mv.values())
    if any_off:
        entry["default-features"] = False
    for a, s in mv.items():
        feats = list(s.get("features", []))
        if any_off and s.get("default-features", True):
            feats.append("default")
        member_fix[(a, name)] = {"features": feats} if feats else {}
    root_deps[name] = entry
    notes.append(f"features differ: {name} (members keep their area's features)")

# --- write members --------------------------------------------------------------------------
sdk_version = area_ws[SDK]["workspace"]["package"]["version"]
licenses = {a: area_ws[a]["workspace"].get("package", {}).get("license") for a in AREAS}


def fix_dep_table(area: str, table) -> None:
    for name in list(table.keys()):
        spec = table[name]
        if isinstance(spec, str):
            continue
        if not spec.get("workspace"):
            continue
        if (area, name) in inline:
            new = tomlkit.inline_table()
            for k, v in inline[(area, name)].items():
                new[k] = v
            for k in ("optional", "features"):
                if k in spec:
                    if k == "features":
                        new["features"] = sorted(set(list(new.get("features", [])) + list(spec["features"])))
                    else:
                        new[k] = spec[k]
            table[name] = new
            continue
        extra = member_fix.get((area, name))
        if extra and extra.get("features"):
            feats = list(spec.get("features", []))
            for f in extra["features"]:
                if f not in feats:
                    feats.append(f)
            if isinstance(spec, dict) and not hasattr(spec, "add"):
                pass
            spec["features"] = feats


def walk_dep_tables(doc):
    for t in DEP_TABLES:
        if t in doc:
            yield doc[t]
    for _, tgt in doc.get("target", {}).items():
        for t in DEP_TABLES:
            if t in tgt:
                yield tgt[t]


for area in AREAS:
    for m in members[area]:
        p = m / "Cargo.toml"
        doc = tomlkit.parse(p.read_text())
        pkg = doc["package"]
        if area == SDK and "version" in pkg and not isinstance(pkg["version"], str):
            pkg["version"] = sdk_version
        if "license" in pkg and not isinstance(pkg["license"], str):
            lic = licenses[area]
            if lic:
                pkg["license"] = lic
            else:
                del pkg["license"]
        for table in walk_dep_tables(doc):
            fix_dep_table(area, table)
        p.write_text(tomlkit.dumps(doc))

# kn/: direct git dependencies become workspace ones; its workspace sections move to the root.
kn_path = root / "kn" / "Cargo.toml"
kdoc = tomlkit.parse(kn_path.read_text())
for t in ("workspace", "patch", "profile"):
    if t in kdoc:
        del kdoc[t]
for table in walk_dep_tables(kdoc):
    for name in list(table.keys()):
        spec = table[name]
        if isinstance(spec, str) or name not in pkg_dir and "git" not in spec:
            continue
        new = tomlkit.inline_table()
        new["workspace"] = True
        feats = list(spec.get("features", []))
        for f in member_fix.get(("kn", name), {}).get("features", []):
            if f not in feats:
                feats.append(f)
        if feats:
            new["features"] = feats
        if spec.get("optional"):
            new["optional"] = True
        table[name] = new
kn_path.write_text(tomlkit.dumps(kdoc))

# --- the root manifest ----------------------------------------------------------------------
lints_rust: dict = {}
lints_clippy: dict = {}
for area in AREAS:
    wl = area_ws[area]["workspace"].get("lints", {})
    lints_rust.update(wl.get("rust", {}))
    lints_clippy.update(wl.get("clippy", {}))
lints_rust.update(kn_doc.get("lints", {}).get("rust", {}))
lints_clippy.update(kn_doc.get("lints", {}).get("clippy", {}))

profiles: dict = {}


def merge(dst: dict, src: dict, path: str) -> None:
    for k, v in src.items():
        if isinstance(v, dict):
            merge(dst.setdefault(k, {}), v, f"{path}.{k}")
        elif k in dst and dst[k] != v:
            sys.exit(f"profile conflict at {path}.{k}: {dst[k]} vs {v}")
        else:
            dst[k] = v


for area in AREAS + ["kn"]:
    merge(profiles, area_ws[area].get("profile", {}), "profile")

patch = kn_doc.get("patch", {})
for area in AREAS:
    for reg, entries in area_ws[area].get("patch", {}).items():
        for k, v in entries.items():
            if patch.get(reg, {}).get(k, v) != v:
                sys.exit(f"patch conflict on {k}")
            patch.setdefault(reg, {})[k] = v

member_globs = ["kn"] + [f"{a}/crates/*" for a in AREAS]
# Members outside the area globs (the kn-sdk-rust conformance stubs).
for area in AREAS:
    globbed = {Path(d).resolve() for d in glob.glob(str(root / area / "crates/*"))}
    for m in members[area]:
        if m.resolve() not in globbed:
            member_globs.append(rel(m))

doc = tomlkit.document()
doc.add(tomlkit.comment("One Cargo workspace for the platform (spec ops/monorepo D4). Generated by"))
doc.add(tomlkit.comment("scripts/monorepo/unify_cargo.py at the move; edited by hand since."))
ws = tomlkit.table()
ws["resolver"] = "3"
ws["members"] = member_globs
ws["exclude"] = EXCLUDE
wp = tomlkit.table()
wp["version"] = "0.0.0"
wp["edition"] = "2024"
wp["rust-version"] = "1.99"
wp["repository"] = REPOSITORY
wp["publish"] = False
ws["package"] = wp
lints = tomlkit.table()
lr = tomlkit.table()
for k, v in lints_rust.items():
    lr[k] = v
lc = tomlkit.table()
for k, v in lints_clippy.items():
    lc[k] = v
lints["rust"] = lr
lints["clippy"] = lc
ws["lints"] = lints
deps = tomlkit.table()
for name in sorted(root_deps):
    it = tomlkit.inline_table()
    spec = root_deps[name]
    for k in ("path", "version", "package", "default-features", "features"):
        if k in spec:
            it[k] = spec[k]
    for k, v in spec.items():
        if k not in it:
            it[k] = v
    deps[name] = it
ws["dependencies"] = deps
doc["workspace"] = ws
prof = tomlkit.table(is_super_table=True)
for k, v in profiles.items():
    prof[k] = v
doc["profile"] = prof
pt = tomlkit.table(is_super_table=True)
for reg, entries in patch.items():
    t = tomlkit.table()
    for k, v in entries.items():
        it = tomlkit.inline_table()
        it.update(v)
        t[k] = it
    pt[reg] = t
doc["patch"] = pt
(root / "Cargo.toml").write_text(tomlkit.dumps(doc))

# --- seed the one Cargo.lock from the old ones -----------------------------------------------
# Every registry and Pingora entry of the old locks; `cargo update --workspace` then adds the
# workspace members and keeps the rest. Where the old locks disagree, the newest version each
# semver class had is tried afterwards (`--precise`), and kept when it resolves.
seed: dict[tuple, dict] = {}
newest: dict[tuple, str] = {}
for area in AREAS + ["kn"]:
    lock = root / area / "Cargo.lock"
    for p in tomllib.loads(lock.read_text())["package"]:
        src = p.get("source", "")
        if not src or ("kelta-io" in src and "pingora" not in src):
            continue
        seed[(p["name"], src, p["version"])] = p
        cls = (p["name"], compat(p["version"]))
        if cls not in newest or vkey(p["version"]) > vkey(newest[cls]):
            newest[cls] = p["version"]
lines = ["version = 4", ""]
for _, p in sorted(seed.items(), key=lambda kv: (kv[0][0], vkey(kv[1]["version"]))):
    lines.append("[[package]]")
    for k in ("name", "version", "source", "checksum"):
        if k in p:
            lines.append(f'{k} = "{p[k]}"')
    if p.get("dependencies"):
        lines.append("dependencies = [")
        lines += [f' "{d}",' for d in p["dependencies"]]
        lines.append("]")
    lines.append("")
(root / "Cargo.lock").write_text("\n".join(lines))

# --- remove the per-area workspace files -----------------------------------------------------
gone = []
for area in AREAS:
    for f in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", ".cargo/config"):
        p = root / area / f
        if p.exists():
            p.unlink()
            gone.append(rel(p))
for f in ("Cargo.lock", ".cargo/config.toml", ".cargo/config"):
    p = root / "kn" / f
    if p.exists():
        p.unlink()
        gone.append(rel(p))
tc = root / "kn" / "rust-toolchain.toml"
if tc.exists():
    tc.rename(root / "rust-toolchain.toml")
for area in AREAS + ["kn"]:
    d = root / area / ".cargo"
    if d.is_dir() and not any(d.iterdir()):
        d.rmdir()

import subprocess
subprocess.run(["cargo", "update", "--workspace", "--quiet"], cwd=root, check=True)
locked = {}
for p in tomllib.loads((root / "Cargo.lock").read_text())["package"]:
    if p.get("source"):
        locked.setdefault((p["name"], compat(p["version"])), p["version"])
for (name, cls), want in sorted(newest.items()):
    have = locked.get((name, cls))
    if have and have != want:
        r = subprocess.run(["cargo", "update", "--quiet", "-p", f"{name}@{have}", "--precise", want],
                           cwd=root, capture_output=True, text=True)
        notes.append(f"lock: {name} {have} -> {want}" + ("" if r.returncode == 0 else " refused, kept " + have))
print(f"members: {sum(len(v) for v in members.values())} packages")
print("removed: " + ", ".join(gone))
for n in notes:
    print(n)
