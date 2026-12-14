#!/usr/bin/env python3
"""distribution.yaml: one releasable Kelta Next platform (spec ops/monorepo D8; spec p1/12).

Usage (from the kn-dev root):

    python3 scripts/distribution.py pin [--commit SHA] [--phase N] [--module NAME=TAG]... [--name NAME] [--version V]
    python3 scripts/distribution.py check
    eval "$(python3 scripts/distribution.py env)"
    python3 scripts/distribution.py get platform.commit
    python3 scripts/distribution.py stack-files <topology> --phase N
    python3 scripts/distribution.py platform-hash [--phase N]

Every command takes `--file` (default: distribution.yaml at the repo root).

A platform version is one kn-dev commit plus its image digests:

    schema: 2
    phase: 5
    name: phase-5
    platform: {commit: <kn-dev main sha>, version: 2026.11.1}   # version only on a release
    images:   {kn-core: {digest: sha256:…, builtFrom: <sha>}, …}  # every image of monorepo/affects.toml
    modules:  {kn-billing: {repo: kelta-io/kn-billing, tag: v0.2.1, commit: …, digest: sha256:…},
               kn-alerting-previous: {repo: kelta-io/kn-alerting, tag: v0.1.0, …}, …}
    infrastructure: {postgres: <image@digest>, …}                 # the compose files' literal images
    gate:     {playwright: <image@digest>}

- **pin** writes the file. The commit is `--commit`, else the newest first-parent commit of
  `main` whose `ghcr.io/kelta-io/<image>:<commit>` exists for every image (CI's Images job pushes
  a complete set on every main push, re-tagging what it did not rebuild). Each image's
  `builtFrom` is its `org.opencontainers.image.revision` label. Out-of-tree modules are the image
  variables the phase's compose files read that no in-tree image provides (kn-billing; from
  phase 6 kn-alerting, kn-alerting-previous and kn-support): each by tag (`--module NAME=TAG`,
  else the current file's), peeled commit and digest. A module key is the variable's name, its
  image `ghcr.io/<repo>`, so two keys may share a repo (kn-alerting and kn-alerting-previous, the
  version before it, spec p6/11 C7). A key with no current entry defaults to the repo
  `kelta-io/<key>` with a trailing `-previous` removed. The
  infrastructure images are the compose files' literal ones; the Playwright image is the version
  every suite of this checkout's `acceptance/` pins. `--phase N` writes `phase: N` and
  `name: phase-N` (unless `--name`); without it the file keeps its phase. `--version` writes
  `platform.version` (release.yml does).
- **check** fails when the file breaks the schema; an image is missing from or unknown to
  `monorepo/affects.toml`; `<image>:<commit>` does not resolve to the pinned digest; an image's
  source label is not kn-dev or its revision label is not `builtFrom`; `builtFrom` is not
  `platform.commit` or an ancestor of it with none of the image's inputs changed in between
  (`scripts/affected.py`); kn-cli's served files differ from the pin; a module's tag does not
  peel to its commit, its image to its digest, or it builds against kn-sdk-rust other than by a
  released mirror tag; a compose file's literal image differs from `infrastructure` or it reads
  an image variable `env` does not export; the Playwright image differs from `@playwright/test` in
  a suite of `acceptance/`; the conformance probe's copy of kn-notify's manifest differs in
  version from `kn-protocol/modules/kn-notify/`; an OpenID conformance suite image
  (`infrastructure.oidf-*`, compose/oidf.yaml) differs from kn-identity/conformance/pins.env's
  (`pin` refuses that drift too); a module's conformance target
  (`acceptance/modules/conformance/<key>.json`) records a `moduleVersion` other than its pinned
  tag without the `v` (spec p6/11 C6).
- **env** prints `export <NAME>_IMAGE=<image@digest>` for every image and module (the name, a
  module's key, upper-cased, `-` to `_`): `KN_IMAGE`, `KN_CORE_IMAGE`, `KN_BILLING_IMAGE`,
  `KN_ALERTING_PREVIOUS_IMAGE`, …
- **get** prints one value by its dotted key; **stack-files** the gate's compose files.
- **platform-hash** (spec p6/11 Q1) prints the SHA-256 of what phase N's stacks run (default 5):
  `platform.commit`, every image's digest, the digests of the modules those stacks read, the
  infrastructure they run and the Playwright image. A later phase's additions leave it unchanged,
  so a Phase 6 group's exit can prove the Phase 5 pass ran the same platform.

The multi-repository form (schema 1, phases 1-4: `services`, `libraries`) is history:
reports/p*-gate.json name distributions of it. `env`, `get` and `stack-files` read it; `pin`
writes the current form; `check` refuses the old one.

Registry: ghcr.io with GHCR_TOKEN or GITHUB_TOKEN (packages: read), else `gh auth token`; there is
no CI-log fallback. KN_DISTRIBUTION_REPO (default kelta-io/kn-dev) names the repository whose
commits and source labels are checked, and KN_IMAGE_TAG_PREFIX the prefix of its image tags (the
rehearsal's `rehearsal-`). Git: this checkout for kn-dev's commits; `git ls-remote` and shallow
fetches of `https://github.com/<repo>` for modules and the kn-sdk-rust mirror.

Python 3.12 + PyYAML and jsonschema (CI: scripts/requirements-distribution.txt). Exit status: 0
done or clean; 1 a check failed or a pin could not be made; 2 bad usage or an unreadable file.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Protocol

import yaml

from oci_verify import DIGEST, HTTP_TIMEOUT, MANIFEST_ACCEPT, SHA, Problem

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "schemas" / "distribution.schema.json"
DEFAULT_FILE = ROOT / "distribution.yaml"
AFFECTS = Path("monorepo") / "affects.toml"
OWNER = "kelta-io"
# The module SDK's release mirror (spec ops/monorepo D9, D13): out-of-tree modules build on its tags.
SDK_MIRROR = f"{OWNER}/kn-sdk-rust"
PLATFORM = "linux/amd64"
# Spec p5/19 C23: the CLI's files. kn-cli's image serves the `kelta` binaries under /cli/, with a
# manifest naming each target's path, SHA-256 and size and a SHA256SUMS. The image's `files` pin
# each target's digest and size; `pin` reads them from the image's manifest, `check` compares the
# manifest, SHA256SUMS and each binary's own digest with them.
CLI_IMAGE = "kn-cli"
CLI_ROOT = "usr/share/nginx/html/cli/"
CLI_TARGETS = ("darwin-arm64", "linux-arm64", "linux-x64")
GIT_TIMEOUT = 300
# How far back `pin` looks on main for a commit with a complete image set.
LOOKBACK = 60
PLAYWRIGHT = "@playwright/test"
HEADER = """\
# kn-dev/distribution.yaml — one releasable Kelta Next platform: one kn-dev commit plus its image
# digests (spec ops/monorepo D8). Written by `scripts/distribution.py pin`; checked by
# `scripts/distribution.py check`; read by the stacks through `scripts/distribution.py env`.
# Never edit a digest by hand.
"""
IMAGE_VAR = re.compile(r"\$\{([A-Za-z0-9_]+)")
GITHUB_URL = re.compile(r"github\.com[:/]+(?P<owner>[A-Za-z0-9-]+)/(?P<repo>[A-Za-z0-9._-]+?)(?:\.git)?(?:[#?/&]|$)")
LOCK_SOURCE = re.compile(r"^git\+(?P<url>[^?#]+)\?(?P<kind>tag|rev|branch)=(?P<ref>[^#]+)#(?P<commit>[0-9a-f]{40})$")


def self_repo() -> str:
    return os.environ.get("KN_DISTRIBUTION_REPO") or f"{OWNER}/kn-dev"


def tag_prefix() -> str:
    return os.environ.get("KN_IMAGE_TAG_PREFIX", "")


def repository(name: str) -> str:
    """`kn-core` → `ghcr.io/kelta-io/kn-core`: every in-tree image is a package of the org."""
    return f"ghcr.io/{OWNER}/{name}"


def module_repository(module: dict[str, Any]) -> str:
    """A module's image repository is its git repo's package: `kelta-io/kn-alerting` →
    `ghcr.io/kelta-io/kn-alerting`, whatever its key (kn-alerting-previous shares it)."""
    return f"ghcr.io/{module['repo']}"


def default_module_repo(key: str) -> str:
    """The repo `pin` assumes for a module key with no current entry: `kelta-io/<key>`, a trailing
    `-previous` removed (`kn-alerting-previous` is kn-alerting at the tag before the pinned one)."""
    return f"{OWNER}/{key.removesuffix('-previous')}"


# --- the file -------------------------------------------------------------------------------


def load_file(path: Path | str) -> dict[str, Any]:
    path = Path(path)  # distribution.yml passes a name: an error there reads as "history form"
    try:
        data = yaml.safe_load(path.read_text())
    except OSError as e:
        raise SystemExit(f"distribution: cannot read {path}: {e.strerror}") from None
    except yaml.YAMLError as e:
        raise SystemExit(f"distribution: {path} is not YAML: {e}") from None
    if not isinstance(data, dict):
        raise SystemExit(f"distribution: {path} is not a mapping")
    return data


def schema_problems(data: Any) -> list[str]:
    import jsonschema

    schema = json.loads(SCHEMA.read_text())
    validator = jsonschema.Draft202012Validator(schema)
    found = []
    for error in sorted(validator.iter_errors(data), key=lambda e: list(e.absolute_path)):
        where = ".".join(str(p) for p in error.absolute_path) or "(top)"
        found.append(f"schema: {where}: {error.message}")
    return found


def is_current(data: dict[str, Any]) -> bool:
    """The one-commit form (schema 2), as opposed to the multi-repository history form."""
    return "platform" in data or data.get("schema") == 2


def env_name(name: str) -> str:
    return re.sub(r"[^A-Z0-9]", "_", name.upper()) + "_IMAGE"


def image_digest(image: str) -> str:
    return image.split("@", 1)[1] if "@" in image else ""


def pinned_images(data: dict[str, Any]) -> dict[str, str]:
    """`{name: image@digest}` of everything `env` exports: images and modules, or (history) the
    old form's services."""
    if not is_current(data):
        return {name: s.get("image", "") for name, s in data["services"].items()}
    found = {name: f"{repository(name)}@{entry['digest']}" for name, entry in data["images"].items()}
    found.update({name: f"{module_repository(entry)}@{entry['digest']}" for name, entry in data.get("modules", {}).items()})
    return found


def env_lines(data: dict[str, Any]) -> list[str]:
    images = pinned_images(data)
    if any(not isinstance(image, str) or not DIGEST.fullmatch(image_digest(image)) for image in images.values()):
        raise Problem("env requires immutable digest-pinned images")
    return [f"export {env_name(name)}={shlex.quote(image)}" for name, image in images.items()]


def _scalar(value: Any) -> str:
    """A plain scalar when YAML reads it back as the same string (a sha of digits it would not)."""
    if type(value) is int:
        return str(value)
    text = str(value)
    try:
        plain = yaml.safe_load(f"{{k: {text}}}") == {"k": text}
    except yaml.YAMLError:
        plain = False
    return text if plain else json.dumps(text)


def _flow(entry: dict[str, Any]) -> str:
    return "{ " + ", ".join(f"{k}: {_flow(v) if isinstance(v, dict) else _scalar(v)}" for k, v in entry.items()) + " }"


def dump(data: dict[str, Any]) -> str:
    """The file's text: one flow mapping per entry, keys aligned."""
    out = [HEADER, f"schema: {data['schema']}", f"phase: {data['phase']}", f"name: {data['name']}",
           f"platform: {_flow(data['platform'])}"]

    def section(key: str, comment: str, entries: dict[str, Any]) -> None:
        out.append(f"{key}:{' ' * max(1, 28 - len(key))}# {comment}" if entries else f"{key}: {{}}{' ' * max(1, 25 - len(key))}# {comment}")
        width = max((len(k) for k in entries), default=0) + 1
        for name, entry in entries.items():
            value = _flow(entry) if isinstance(entry, dict) else _scalar(entry)
            out.append(f"  {(name + ':').ljust(width)} {value}")

    section("images", "ghcr.io/kelta-io/<name>:<platform.commit>, by digest", data["images"])
    section("modules", "out-of-tree modules: tag, commit, image by digest", data["modules"])
    section("infrastructure", "third-party images of the stacks", data["infrastructure"])
    section("gate", "what the gate runs the platform with", data["gate"])
    return "\n".join(out) + "\n"


# --- manifests ------------------------------------------------------------------------------


@dataclass(frozen=True)
class Dep:
    """A git dependency on a repo of OWNER, as one manifest names it."""

    repo: str  # owner/name
    kind: str  # tag | rev | branch | none
    ref: str
    where: str  # "<repo>@<ref>:<path>"


def _repo_of(url: str) -> str | None:
    m = GITHUB_URL.search(url)
    if not m or m.group("owner") != OWNER:
        return None
    return f"{OWNER}/{m.group('repo')}"


def _cargo_tables(doc: dict[str, Any]):
    for key in ("dependencies", "dev-dependencies", "build-dependencies"):
        yield doc.get(key, {})
    workspace = doc.get("workspace", {})
    for key in ("dependencies", "dev-dependencies", "build-dependencies"):
        yield workspace.get(key, {})
    for target in doc.get("target", {}).values():
        for key in ("dependencies", "dev-dependencies", "build-dependencies"):
            yield target.get(key, {})
    for patched in doc.get("patch", {}).values():
        yield patched


def cargo_deps(text: str, where: str) -> list[Dep]:
    """Every kelta-io git dependency of a Cargo.toml, `[patch]` included."""
    doc = tomllib.loads(text)
    deps = []
    for table in _cargo_tables(doc):
        for spec in table.values():
            if not isinstance(spec, dict) or "git" not in spec:
                continue
            repo = _repo_of(spec["git"])
            if repo is None:
                continue
            kind = next((k for k in ("tag", "rev", "branch") if k in spec), "none")
            deps.append(Dep(repo, kind, str(spec.get(kind, "")), where))
    return deps


def lock_sources(text: str) -> list[tuple[str, str, str, str]]:
    """`(repo, kind, ref, commit)` of every kelta-io git package in a Cargo.lock."""
    doc = tomllib.loads(text)
    found = set()
    for package in doc.get("package", []):
        m = LOCK_SOURCE.match(package.get("source", ""))
        if not m:
            continue
        repo = _repo_of(m.group("url"))
        if repo:
            found.add((repo, m.group("kind"), m.group("ref"), m.group("commit")))
    return sorted(found)


def playwright_version(package_json: str, package_lock: str | None) -> str | None:
    """The installed @playwright/test: the lock's version when there is a lock, else the pin."""
    if package_lock:
        lock = json.loads(package_lock)
        entry = (lock.get("packages") or {}).get(f"node_modules/{PLAYWRIGHT}")
        if entry and entry.get("version"):
            return entry["version"]
    doc = json.loads(package_json)
    for key in ("devDependencies", "dependencies"):
        version = (doc.get(key) or {}).get(PLAYWRIGHT)
        if version:
            return version
    return None


def playwright_image_version(image: str) -> str | None:
    m = re.match(r"^[^@]*/playwright:v(?P<v>[0-9][^-@]*)", image)
    return m.group("v") if m else None


def acceptance_playwright(root: Path = ROOT) -> dict[str, str]:
    """`{"acceptance/<suite>/package.json": version}` of every suite of this checkout with
    @playwright/test: the version its lock installs, else the one it names."""
    versions = {}
    for manifest in sorted((root / "acceptance").glob("*/package.json")):
        lock_path = manifest.with_name("package-lock.json")
        lock = lock_path.read_text(encoding="utf-8") if lock_path.exists() else None
        version = playwright_version(manifest.read_text(encoding="utf-8"), lock)
        if version:
            versions[manifest.relative_to(root).as_posix()] = version
    return versions


def image_names(root: Path = ROOT) -> list[str]:
    """Every image kn-dev's CI pushes: `monorepo/affects.toml`'s `[images]`."""
    return sorted(tomllib.loads((root / AFFECTS).read_text())["images"])


# --- compose --------------------------------------------------------------------------------


class _ComposeLoader(yaml.SafeLoader):
    """Compose YAML: `!reset` and `!override` read as the value they carry."""


def _tagged(loader: yaml.SafeLoader, _suffix: str, node: yaml.Node) -> Any:
    if isinstance(node, yaml.MappingNode):
        return loader.construct_mapping(node, deep=True)
    if isinstance(node, yaml.SequenceNode):
        return loader.construct_sequence(node, deep=True)
    return loader.construct_scalar(node)


_ComposeLoader.add_multi_constructor("!", _tagged)


def compose_files(root: Path) -> list[Path]:
    return sorted(root.glob("compose*.yaml")) + sorted((root / "compose").glob("**/*.yaml"))


def distribution_phase(data: dict[str, Any]) -> int:
    """The file's phase; a historical file without one is phase 1."""
    phase = data.get("phase", 1)
    if type(phase) is not int or phase < 1:
        raise Problem("distribution phase must be a positive integer")
    return phase


def compose_services(root: Path, phase: int = 1) -> dict[str, dict[str, Any]]:
    """Actual compose services through phase; validate every explicit minimum-phase marker."""
    if type(phase) is not int or phase < 1:
        raise Problem("compose phase must be a positive integer")
    found = {}
    for path in compose_files(root):
        doc = yaml.load(path.read_text(), Loader=_ComposeLoader) or {}
        minimum = doc.get("x-kn-phase", 1)
        if type(minimum) is not int or minimum < 1:
            raise Problem(f"{path.relative_to(root)}: x-kn-phase must be a positive integer")
        if minimum > phase:
            continue
        services = doc.get("services") or {}
        found[str(path.relative_to(root))] = {k: v or {} for k, v in services.items()}
    return found


def platform_service_names(root: Path, phase: int) -> list[str]:
    """The images a phase's stacks read: one per image variable `KN_<NAME>_IMAGE` a compose file
    through that phase reads (`kn` for `KN_IMAGE`), sorted."""
    names = set()
    for services in compose_services(root, phase).values():
        for service in services.values():
            for variable in IMAGE_VAR.findall(str(service.get("image", ""))):
                if not variable.startswith("KN_") or not variable.endswith("_IMAGE"):
                    raise Problem(f"the stacks read an unknown image variable: {variable}")
                names.add(variable.removesuffix("_IMAGE").lower().replace("_", "-"))
    if not names:
        raise Problem("the stacks read no platform image variable")
    return sorted(names)


# The overlays every stack layers on its base file, by phase and purpose (test, gate).
OVERLAYS = "compose/overlays"


def gate_stack_files(root: Path, topology: str, phase: int) -> list[str]:
    """One ordered gate stack, cumulative overlays, with no missing phase2 fallback.

    The base stack (`compose.yaml` or `compose.split.yaml`, at the root: the first file sets the
    project directory every relative path resolves against) comes first, then its test and gate
    overlays from OVERLAYS. Each phase m >= 2 adds its shared overlay, the split overlay (split),
    and its gate overlay last. From phase 3 (spec p3/16 C4) the phase's test overlay joins before
    its gate overlay: `p<m>.test.yaml` (all-in-one) or `split.p<m>.test.yaml` (split), so a test
    service such as the GitHub stand-in runs in the gate and never in a dev stack. Phase 2's
    overlays are required; a later phase's are each optional. A split stack layers
    `split.p<m>.gate.yaml` in place of the shared gate overlay when it exists (spec p4/01 C24: a
    gate overlay that changes a service only one topology runs). Every overlay present declares
    `x-kn-phase: m`."""
    if topology not in ("all-in-one", "split") or type(phase) is not int or phase < 1:
        raise Problem("gate stack requires a known topology and positive phase")
    base, prefix = ("compose.yaml", "") if topology == "all-in-one" else ("compose.split.yaml", "split.")
    files = [base, f"{OVERLAYS}/{prefix}test.yaml", f"{OVERLAYS}/{prefix}gate.yaml"]
    for minimum in range(2, phase + 1):
        overlays = [f"{OVERLAYS}/p{minimum}.yaml"]
        if topology == "split":
            overlays.append(f"{OVERLAYS}/split.p{minimum}.yaml")
        if minimum >= 3:
            overlays.append(f"{OVERLAYS}/{prefix}p{minimum}.test.yaml")
        gate = f"{OVERLAYS}/p{minimum}.gate.yaml"
        if topology == "split" and minimum >= 3 and (root / f"{OVERLAYS}/split.p{minimum}.gate.yaml").exists():
            gate = f"{OVERLAYS}/split.p{minimum}.gate.yaml"
        overlays.append(gate)
        for name in overlays:
            path = root / name
            if not path.exists() and minimum > 2:
                continue
            if not path.is_file() or path.is_symlink():
                raise Problem(f"phase{minimum} gate overlay is unavailable: {name}")
            document = yaml.load(path.read_text(), Loader=_ComposeLoader) or {}
            marker = document.get("x-kn-phase")
            if type(marker) is not int or marker != minimum:
                raise Problem(f"{name}: phase overlay must declare x-kn-phase: {minimum}")
            files.append(name)
    for name in files:
        if not (root / name).is_file() or (root / name).is_symlink():
            raise Problem(f"gate stack file is unavailable: {name}")
    return files


def _compose_phase(root: Path, file: str) -> int:
    """A compose file's minimum phase, already validated by `compose_services`."""
    doc = yaml.load((root / file).read_text(), Loader=_ComposeLoader) or {}
    return doc.get("x-kn-phase", 1)


# Compose services that run another infrastructure entry's image and have no entry of their own:
# each is checked against its owner's image instead. compose/oidf.yaml's TLS front is the suite's
# pinned nginx with its own config (spec p5/23 D2), and so is compose/client-docs.yaml's client
# document host (spec p8/07 §6), and so is the Phase 9 test overlays' TLS front of the edge, a TCP
# pass-through (spec p9/14 C5).
SHARED_IMAGES = {"oidf-front": "oidf-nginx", "client-docs": "oidf-nginx", "edge-tls-front": "oidf-nginx"}


def compose_infrastructure(root: Path, phase: int = 1) -> tuple[dict[str, str], list[str]]:
    """The literal images of services that build nothing, by service name, and conflicts. A file of
    a later phase overrides an earlier phase's image, as it does when compose merges the stack."""
    images: dict[str, str] = {}
    origins: dict[str, int] = {}
    problems = []
    found = compose_services(root, phase)
    for file in sorted(found, key=lambda file: _compose_phase(root, file)):
        minimum = _compose_phase(root, file)
        for name, service in found[file].items():
            image = service.get("image")
            if not isinstance(image, str) or "${" in image or "build" in service:
                continue
            if name in images and images[name] != image and origins[name] == minimum:
                problems.append(f"{file}: {name} runs {image}, another compose file {images[name]}")
                continue
            images[name] = image
            origins[name] = minimum
    for name, owner in SHARED_IMAGES.items():
        if name in images and images.pop(name) != images.get(owner):
            problems.append(f"{name} runs another image than {owner}, whose image it shares: run {images.get(owner) or 'that one'}")
    return images, problems


# --- sources: git, registries ---------------------------------------------------------------


@dataclass(frozen=True)
class ImageFile:
    """A regular file of an image's linux/amd64 filesystem: its digest, its size and, when it is
    small, its text."""

    sha256: str
    size: int
    text: str | None = None


# What `digest` says when the image does not exist.
NO_IMAGE = "no such image"


class Sources(Protocol):
    # kn-dev's own history (this checkout).
    def history(self, branch: str, limit: int) -> list[str]: ...
    def is_ancestor(self, older: str, newer: str) -> bool: ...
    def changed(self, older: str, newer: str) -> list[str]: ...
    # Other repositories: modules and the kn-sdk-rust mirror.
    def peel(self, repo: str, tag: str) -> str | None: ...
    def files(self, repo: str, commit: str) -> list[str]: ...
    def read(self, repo: str, commit: str, path: str) -> str | None: ...
    # Registries.
    def digest(self, name: str, ref: str) -> tuple[str | None, str]: ...
    def provenance(self, image: str, repo: str) -> dict[str, Any]: ...
    def image_files(self, image: str, prefix: str) -> dict[str, ImageFile]: ...


def parse_ls_remote(text: str, tag: str) -> str | None:
    """The commit a tag names: the peeled `^{}` line of an annotated tag, else the tag's own."""
    direct = peeled = None
    for line in text.splitlines():
        sha, _, ref = line.partition("\t")
        if ref == f"refs/tags/{tag}^{{}}":
            peeled = sha
        elif ref == f"refs/tags/{tag}":
            direct = sha
    return peeled or direct


def _run(args: list[str], cwd: Path | None = None, check: bool = True) -> subprocess.CompletedProcess[str]:
    try:
        return subprocess.run(args, cwd=cwd, check=check, capture_output=True, text=True, timeout=GIT_TIMEOUT)
    except subprocess.CalledProcessError as e:
        lines = e.stderr.strip().splitlines()
        last = " | ".join(line.strip() for line in lines[-4:] if line.strip()) if lines else str(e)
        raise Problem(f"{' '.join(args[:3])} …: {last}") from None
    except subprocess.TimeoutExpired:
        raise Problem(f"{' '.join(args[:3])} … timed out after {GIT_TIMEOUT}s") from None


class LiveSources:
    """kn-dev's history from this checkout, other repositories over https://github.com (with
    whatever credentials git has), registries over HTTPS."""

    def __init__(self, cache: Path, root: Path = ROOT) -> None:
        self.cache = cache
        self.root = root
        self._peeled: dict[tuple[str, str], str | None] = {}
        self._token_read = False
        self._token: str | None = None

    def url(self, repo: str) -> str:
        return f"https://github.com/{repo}"

    # -- kn-dev --

    def _has(self, git_dir: Path, commit: str) -> bool:
        return _run(["git", "cat-file", "-e", f"{commit}^{{commit}}"], cwd=git_dir, check=False).returncode == 0

    def _local(self, commit: str) -> None:
        """A kn-dev commit in this checkout, fetched from origin when a shallow clone lacks it."""
        if not SHA.fullmatch(commit):
            raise Problem(f"{commit!r} is not a full commit")
        if not self._has(self.root, commit):
            _run(["git", "fetch", "-q", "origin", commit], cwd=self.root)

    def history(self, branch: str, limit: int) -> list[str]:
        ref = f"origin/{branch}"
        if _run(["git", "rev-parse", "-q", "--verify", ref], cwd=self.root, check=False).returncode != 0:
            _run(["git", "fetch", "-q", "origin", f"{branch}:refs/remotes/origin/{branch}"], cwd=self.root)
        return _run(["git", "rev-list", "--first-parent", "-n", str(limit), ref], cwd=self.root).stdout.split()

    def is_ancestor(self, older: str, newer: str) -> bool:
        self._local(older)
        self._local(newer)
        return _run(["git", "merge-base", "--is-ancestor", older, newer], cwd=self.root, check=False).returncode == 0

    def changed(self, older: str, newer: str) -> list[str]:
        self._local(older)
        self._local(newer)
        out = _run(["git", "diff", "--name-only", "--no-renames", older, newer], cwd=self.root).stdout
        return [line for line in out.splitlines() if line]

    # -- other repositories --

    def peel(self, repo: str, tag: str) -> str | None:
        if (repo, tag) not in self._peeled:
            out = _run(["git", "ls-remote", self.url(repo), f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}"]).stdout
            self._peeled[(repo, tag)] = parse_ls_remote(out, tag)
        return self._peeled[(repo, tag)]

    def _git_dir(self, repo: str, commit: str) -> Path:
        git_dir = self.cache / (repo.replace("/", "__") + ".git")
        if not git_dir.exists():
            _run(["git", "init", "-q", "--bare", str(git_dir)])
        if not self._has(git_dir, commit):
            for attempt in range(3):
                try:
                    _run(["git", "fetch", "-q", "--depth", "1", self.url(repo), commit], cwd=git_dir)
                    break
                except Problem as e:
                    if attempt == 2 or "Could not read from remote repository" not in str(e):
                        raise Problem(f"fetching {repo}@{commit[:12]} failed: {e}") from None
                    time.sleep(4)
        return git_dir

    def files(self, repo: str, commit: str) -> list[str]:
        return _run(["git", "ls-tree", "-r", "--name-only", commit], cwd=self._git_dir(repo, commit)).stdout.splitlines()

    def read(self, repo: str, commit: str, path: str) -> str | None:
        done = _run(["git", "show", f"{commit}:{path}"], cwd=self._git_dir(repo, commit), check=False)
        return done.stdout if done.returncode == 0 else None

    # -- registries --

    def _user_token(self) -> str | None:
        if not self._token_read:
            self._token_read = True
            self._token = os.environ.get("GHCR_TOKEN") or os.environ.get("GITHUB_TOKEN")
            if not self._token and shutil.which("gh"):
                done = subprocess.run(["gh", "auth", "token"], capture_output=True, text=True, timeout=30)
                self._token = done.stdout.strip() if done.returncode == 0 else None
        return self._token or None

    def _bearer(self, challenge: str, host: str) -> str:
        params = dict(re.findall(r'(\w+)="([^"]*)"', challenge))
        query = urllib.parse.urlencode({k: v for k, v in params.items() if k in ("service", "scope")})
        token_request = urllib.request.Request(f"{params.get('realm', '')}?{query}")
        user_token = self._user_token() if host == "ghcr.io" else None
        if user_token:
            basic = base64.b64encode(f"x:{user_token}".encode()).decode()
            token_request.add_header("Authorization", f"Basic {basic}")
        with urllib.request.urlopen(token_request, timeout=HTTP_TIMEOUT) as response:
            body = json.load(response)
        return f"Bearer {body.get('token') or body.get('access_token')}"

    def digest(self, name: str, ref: str) -> tuple[str | None, str]:
        """`(digest, how)` of `<name>:<ref>`: HEAD of the manifest, with a bearer token on 401."""
        host, _, path = name.partition("/")
        url = f"https://{host}/v2/{path}/manifests/{ref}"
        headers = {"Accept": MANIFEST_ACCEPT}
        for _ in range(2):
            request = urllib.request.Request(url, method="HEAD", headers=headers)
            try:
                with urllib.request.urlopen(request, timeout=HTTP_TIMEOUT) as response:
                    return response.headers.get("Docker-Content-Digest"), "registry"
            except urllib.error.HTTPError as e:
                challenge = e.headers.get("WWW-Authenticate", "")
                if e.code == 404:
                    return None, NO_IMAGE
                if e.code != 401 or "Authorization" in headers or not challenge.lower().startswith("bearer"):
                    hint = ": the token cannot read the package (read:packages; in CI, packages: read)" if e.code in (401, 403) else ""
                    return None, f"{host} answered {e.code}{hint}"
                try:
                    headers["Authorization"] = self._bearer(challenge, host)
                except urllib.error.HTTPError as e2:
                    return None, f"{host} token endpoint answered {e2.code}"
            except urllib.error.URLError as e:
                raise Problem(f"{host}: {e.reason}") from None
        return None, f"{host} answered 401"

    def provenance(self, image: str, repo: str) -> dict[str, Any]:
        """The image's verified source and revision labels (oci_verify), read by digest."""
        from oci_verify import Registry, verify

        name = image.split("@", 1)[0]
        return verify(Registry(name, self._user_token()).fetch, image, repo, None, PLATFORM)

    # Files of at most this size keep their text (manifest.json, SHA256SUMS).
    IMAGE_TEXT_LIMIT = 1024 * 1024

    def _registry_get(self, name: str, kind: str, ref: str):
        """An open response for `<name>/<kind>/<ref>` (a manifest or a blob), with a bearer token
        on 401; redirects to the blob store are followed without the token."""
        host, _, path = name.partition("/")
        url = f"https://{host}/v2/{path}/{kind}/{ref}"
        headers = {"Accept": MANIFEST_ACCEPT}
        for _ in range(2):
            request = urllib.request.Request(url, headers=headers)
            try:
                return urllib.request.urlopen(request, timeout=HTTP_TIMEOUT)
            except urllib.error.HTTPError as e:
                challenge = e.headers.get("WWW-Authenticate", "")
                e.close()
                if e.code != 401 or "Authorization" in headers or not challenge.lower().startswith("bearer"):
                    raise Problem(f"{name}/{kind}/{ref}: HTTP {e.code}") from None
                headers["Authorization"] = self._bearer(challenge, host)
            except urllib.error.URLError as e:
                raise Problem(f"{host}: {e.reason}") from None
        raise Problem(f"{name}/{kind}/{ref}: the registry refused the token")

    def image_files(self, image: str, prefix: str) -> dict[str, ImageFile]:
        """Every regular file under `prefix` in the linux/amd64 filesystem of `image` (by digest),
        each hashed as it streams from its layer; a later layer replaces or deletes (whiteout) an
        earlier layer's file."""
        name, digest = image.split("@", 1)[0], image_digest(image)
        with self._registry_get(name, "manifests", digest) as response:
            manifest = json.load(response)
        if "manifests" in manifest:
            chosen = [
                m["digest"] for m in manifest["manifests"]
                if m.get("platform", {}).get("os") == "linux" and m.get("platform", {}).get("architecture") == "amd64"
            ]
            if not chosen:
                raise Problem(f"{image}: no linux/amd64 image")
            with self._registry_get(name, "manifests", chosen[0]) as response:
                manifest = json.load(response)
        found: dict[str, ImageFile] = {}
        for layer in manifest.get("layers", []):
            with self._registry_get(name, "blobs", layer["digest"]) as response:
                with tarfile.open(fileobj=response, mode="r|*") as tar:
                    for member in tar:
                        path = member.name.removeprefix("./")
                        base = path.rsplit("/", 1)[-1]
                        if base.startswith(".wh."):
                            # A whiteout deletes one path of the lower layers; an opaque one
                            # (`.wh..wh..opq`) everything in its directory.
                            directory = path[: len(path) - len(base)]
                            gone = directory if base == ".wh..wh..opq" else directory + base.removeprefix(".wh.")
                            for key in list(found):
                                full = prefix + key
                                if full == gone or full.startswith(gone.rstrip("/") + "/"):
                                    del found[key]
                            continue
                        if not path.startswith(prefix) or not member.isfile():
                            continue
                        reader = tar.extractfile(member)
                        hasher, kept = hashlib.sha256(), bytearray()
                        while chunk := reader.read(1 << 20):
                            hasher.update(chunk)
                            if member.size <= self.IMAGE_TEXT_LIMIT:
                                kept += chunk
                        text = kept.decode("utf-8", "replace") if member.size <= self.IMAGE_TEXT_LIMIT else None
                        found[path.removeprefix(prefix)] = ImageFile(hasher.hexdigest(), member.size, text)
        return found


# --- check ----------------------------------------------------------------------------------


def rebuilt_by(paths: list[str], image: str, root: Path, span: tuple[str, str] | None = None) -> str | None:
    """Why CI's Images job would rebuild `image` for these changed paths (scripts/affected.py), or
    None when none of its inputs changed. `span` is the two commits the paths come from: with it
    a Cargo.lock change counts by content, as CI counts it; without it, it rebuilds everything."""
    import affected

    lock = affected.git_lock_changed(*span, root) if span and "Cargo.lock" in paths else None
    result = affected.compute(paths, root, lock_changed=lock)
    if result.everything:
        return "a root build input changed: " + "; ".join(result.why[:3])
    return result.images.get(image)


def image_problems(data: dict[str, Any], sources: Sources, root: Path) -> list[str]:
    """Every image of affects.toml is pinned, at `:<commit>`, built from `builtFrom` (its revision
    label) with no input changed between `builtFrom` and the commit."""
    problems = []
    commit = data["platform"]["commit"]
    known = image_names(root)
    for name in sorted(set(known) - set(data["images"])):
        problems.append(f"images.{name}: monorepo/affects.toml builds it, the file does not pin it")
    for name in sorted(set(data["images"]) - set(known)):
        problems.append(f"images.{name}: not an image of monorepo/affects.toml")
    for name, entry in data["images"].items():
        if name not in known:
            continue
        ref = tag_prefix() + commit
        digest, how = sources.digest(repository(name), ref)
        if digest != entry["digest"]:
            problems.append(f"images.{name}: {repository(name)}:{ref} is {digest or 'unresolved'} ({how}), not {entry['digest']}")
            continue
        try:
            proof = sources.provenance(f"{repository(name)}@{entry['digest']}", self_repo())
        except Problem as e:
            problems.append(f"images.{name}: {e}")
            continue
        if proof["revision"] != entry["builtFrom"]:
            problems.append(f"images.{name}: built from {proof['revision']} (revision label), the file says {entry['builtFrom']}")
            continue
        built = entry["builtFrom"]
        if built == commit:
            continue
        if not sources.is_ancestor(built, commit):
            problems.append(f"images.{name}: builtFrom {built} is not an ancestor of {commit}")
            continue
        try:
            why = rebuilt_by(sources.changed(built, commit), name, root, (built, commit))
        except Exception as e:  # noqa: BLE001 - an unreadable affected set never passes
            why = f"the affected set failed: {e!r}"
        if why:
            problems.append(f"images.{name}: built from {built[:12]}, but its inputs changed before {commit[:12]} ({why})")
    if CLI_IMAGE in data["images"]:
        problems += cli_files_problems(data["images"][CLI_IMAGE], sources)
    return problems


def module_problems(data: dict[str, Any], sources: Sources) -> list[str]:
    """An out-of-tree module (spec ops/monorepo D8): its tag peels to its commit, its image
    `:<commit>` to its digest, and it builds on kn-sdk-rust only by a released mirror tag (D9),
    which its Cargo.lock locks at that tag's commit."""
    problems = []
    for name, module in data.get("modules", {}).items():
        repo, commit = module["repo"], module["commit"]
        peeled = sources.peel(repo, module["tag"])
        if peeled != commit:
            problems.append(f"modules.{name}: {repo} {module['tag']} is {peeled or 'not a tag'}, not {commit}")
            continue
        digest, how = sources.digest(module_repository(module), commit)
        if digest != module["digest"]:
            problems.append(f"modules.{name}: {module_repository(module)}:{commit} is {digest or 'unresolved'} ({how}), not {module['digest']}")
        sdk_tags = set()
        for path in sources.files(repo, commit):
            parts = path.split("/")
            if parts[-1] != "Cargo.toml" or "target" in parts:
                continue
            where = f"{name}@{module['tag']}:{path}"
            try:
                deps = cargo_deps(sources.read(repo, commit, path) or "", where)
            except tomllib.TOMLDecodeError as e:
                problems.append(f"modules.{name}: {where}: {e}")
                continue
            for dep in deps:
                if dep.repo != SDK_MIRROR:
                    continue
                if dep.kind != "tag":
                    problems.append(f"modules.{name}: {where} names {SDK_MIRROR} by {dep.kind} {dep.ref!r}, not a released tag")
                    continue
                sdk_tags.add(dep.ref)
        if len(sdk_tags) > 1:
            problems.append(f"modules.{name}: builds on {len(sdk_tags)} tags of {SDK_MIRROR}: {', '.join(sorted(sdk_tags))}")
        released = {}
        for tag in sorted(sdk_tags):
            released[tag] = sources.peel(SDK_MIRROR, tag)
            if released[tag] is None:
                problems.append(f"modules.{name}: {SDK_MIRROR} has no released tag {tag}")
        lock = sources.read(repo, commit, "Cargo.lock") or ""
        for locked_repo, kind, ref, locked in lock_sources(lock):
            if locked_repo != SDK_MIRROR:
                continue
            if kind != "tag" or ref not in released or released[ref] != locked:
                problems.append(f"modules.{name}: Cargo.lock locks {SDK_MIRROR} {kind} {ref} at {locked}, not a released tag's commit")
    return problems


def _cli_manifest(entry: dict[str, Any], found: dict[str, ImageFile]) -> tuple[dict[str, Any] | None, list[str]]:
    """kn-cli's served manifest, checked against the image's build commit (spec p5/19 C22, C28)."""
    served = found.get("manifest.json")
    if served is None or served.text is None:
        return None, [f"images.{CLI_IMAGE}: the image serves no /cli/manifest.json"]
    try:
        manifest = json.loads(served.text)
    except json.JSONDecodeError:
        return None, [f"images.{CLI_IMAGE}: /cli/manifest.json is not JSON"]
    problems = []
    if manifest.get("commit") != entry.get("builtFrom"):
        problems.append(f"images.{CLI_IMAGE}: the image's manifest names commit {manifest.get('commit')}, the image was built from {entry.get('builtFrom')}")
    targets = manifest.get("targets") if isinstance(manifest.get("targets"), dict) else {}
    if sorted(targets) != list(CLI_TARGETS):
        problems.append(f"images.{CLI_IMAGE}: the manifest's targets are {sorted(targets)}, not {list(CLI_TARGETS)}")
    return manifest, problems


def cli_pin_files(entry: dict[str, Any], sources: Sources) -> dict[str, dict[str, Any]]:
    """`pin`: kn-cli's `files`, each target's SHA-256 and size as the image's manifest names them
    (spec p5/19 C23). `check` then proves the binaries match."""
    image = f"{repository(CLI_IMAGE)}@{entry['digest']}"
    manifest, problems = _cli_manifest(entry, sources.image_files(image, CLI_ROOT))
    if problems or manifest is None:
        raise Problem("; ".join(problems))
    return {
        target: {"sha256": manifest["targets"][target]["sha256"], "size": manifest["targets"][target]["size"]}
        for target in CLI_TARGETS
    }


def cli_files_problems(entry: dict[str, Any], sources: Sources) -> list[str]:
    """Spec p5/19 C23: kn-cli's image serves exactly the pinned files: its manifest and its
    SHA256SUMS name each target's pinned digest (and the manifest its size), and each binary's own
    digest and size are the pin's."""
    pinned = entry.get("files")
    if not isinstance(pinned, dict) or sorted(pinned) != list(CLI_TARGETS):
        return [f"images.{CLI_IMAGE}: files pins {sorted(pinned or {})}, not {list(CLI_TARGETS)}: run pin"]
    found = sources.image_files(f"{repository(CLI_IMAGE)}@{entry['digest']}", CLI_ROOT)
    manifest, problems = _cli_manifest(entry, found)
    if manifest is None:
        return problems
    sums_file = found.get("SHA256SUMS")
    sums: dict[str, str] = {}
    for line in (sums_file.text if sums_file and sums_file.text else "").splitlines():
        digest, _, name = line.partition("  ")
        sums[name] = digest
    for target in CLI_TARGETS:
        pin_entry = pinned[target]
        served = manifest.get("targets", {}).get(target) or {}
        name = f"kelta-{target}"
        if (served.get("sha256"), served.get("size")) != (pin_entry["sha256"], pin_entry["size"]):
            problems.append(f"images.{CLI_IMAGE}: the manifest's {target} is {served.get('sha256')} ({served.get('size')} bytes), the pin {pin_entry['sha256']} ({pin_entry['size']})")
        if sums.get(name) != pin_entry["sha256"]:
            problems.append(f"images.{CLI_IMAGE}: SHA256SUMS names {name} {sums.get(name) or 'nowhere'}, the pin {pin_entry['sha256']}")
        path = str(served.get("path") or "")
        binary = found.get(path.removeprefix("/cli/")) if path.startswith("/cli/releases/") else None
        if binary is None:
            problems.append(f"images.{CLI_IMAGE}: the image serves no file at {path or target}")
        elif (binary.sha256, binary.size) != (pin_entry["sha256"], pin_entry["size"]):
            problems.append(f"images.{CLI_IMAGE}: {path} is {binary.sha256} ({binary.size} bytes), the pin {pin_entry['sha256']} ({pin_entry['size']})")
    return problems


# Spec p4/15 C6: the conformance probe's copy of kn-notify's manifest (a native module serves none)
# carries the version of the manifest kn-notify reads in place (spec ops/monorepo D6).
NOTIFY_MANIFEST = Path("acceptance/modules/conformance/inputs/kn-notify/kn-module.json")
NOTIFY_SOURCE = Path("kn-protocol/modules/kn-notify/kn-module.json")


def notify_manifest_problems(data: dict[str, Any], root: Path) -> list[str]:
    path, source = root / NOTIFY_MANIFEST, root / NOTIFY_SOURCE
    if distribution_phase(data) < 4 or "kn-notify" not in data["images"] or not path.is_file() or not source.is_file():
        return []
    try:
        copy = json.loads(path.read_text(encoding="utf-8")).get("version")
        want = json.loads(source.read_text(encoding="utf-8")).get("version")
    except (json.JSONDecodeError, AttributeError):
        return [f"{NOTIFY_MANIFEST} or {NOTIFY_SOURCE}: not a JSON manifest"]
    if copy != want:
        return [f"{NOTIFY_MANIFEST}: version {copy}, but {NOTIFY_SOURCE} is {want}: copy it from there"]
    return []


# Spec p5/23 C9: the conformance probe's copies of kn-mcp's, kn-observability's, kn-notify's (and kn-files', p6/11)
# version files (a native module serves none) are kn-protocol's files as they are, byte for byte:
# the kit checks the copy's digests, and the twin runs the version the same commit pins. kn-notify's
# copy went stale once (#609; gate run 44772572476 `version.digests`).
NATIVE_COPIES = {
    "kn-notify": (Path("acceptance/modules/conformance/inputs/kn-notify"), Path("kn-protocol/modules/kn-notify")),
    "kn-mcp": (Path("acceptance/modules/conformance/inputs/kn-mcp"), Path("kn-protocol/modules/kn-mcp")),
    "kn-observability": (
        Path("acceptance/modules/conformance/inputs/kn-observability"),
        Path("kn-protocol/modules/kn-observability"),
    ),
    # Spec p6/11 C6: kn-files' twin (conformance-files.sh), from phase 6 when kn-files is pinned.
    "kn-files": (Path("acceptance/modules/conformance/inputs/kn-files"), Path("kn-protocol/modules/kn-files")),
}


def native_copy_problems(data: dict[str, Any], root: Path) -> list[str]:
    problems: list[str] = []
    if distribution_phase(data) < 5:
        return problems
    for module, (copy, source) in NATIVE_COPIES.items():
        if module not in data["images"] or not (root / copy).is_dir() or not (root / source).is_dir():
            continue
        files = sorted(p.relative_to(root / copy) for p in (root / copy).rglob("*") if p.is_file())
        for required in (Path("kn-module.json"), Path("kn-package.json")):
            if required not in files:
                problems.append(f"{copy}: no {required}: copy it from {source}")
        for relative in files:
            original = root / source / relative
            if not original.is_file() or original.read_bytes() != (root / copy / relative).read_bytes():
                problems.append(f"{copy / relative}: differs from {source / relative}: copy it from there")
    return problems

# Spec p6/11 C6: a module's conformance target, `acceptance/modules/conformance/<key>.json`, holds the
# outcomes of the kit's report at the pinned tag. `moduleVersion` is the version that report names
# (the report's `module.version`, the manifest's): it must be the pinned tag without its `v`, so a
# pin that moves a module also moves its expected outcomes. A target without it records none.
CONFORMANCE_TARGETS = Path("acceptance/modules/conformance")


def conformance_target_problems(data: dict[str, Any], root: Path) -> list[str]:
    problems = []
    for name, module in data.get("modules", {}).items():
        path = CONFORMANCE_TARGETS / f"{name}.json"
        if not (root / path).is_file():
            continue
        try:
            recorded = json.loads((root / path).read_text(encoding="utf-8")).get("moduleVersion")
        except (json.JSONDecodeError, AttributeError):
            problems.append(f"{path}: not a JSON object")
            continue
        want = str(module["tag"]).removeprefix("v")
        if recorded is not None and recorded != want:
            problems.append(f"{path}: moduleVersion {recorded}, but modules.{name} pins {module['tag']}: take the outcomes from its report at that tag")
    return problems


# The OpenID conformance suite's services in the Phase 5 gate stacks (compose/oidf.yaml, spec p5/23
# C8) and the kn-identity/conformance/pins.env variable each must run: the gate proves the images
# the nightly pins, and pins.env stays the one place a suite release is chosen.
OIDF_PINS = Path("kn-identity/conformance/pins.env")
OIDF_IMAGES = {"oidf-server": "SUITE_SERVER_IMAGE", "oidf-nginx": "SUITE_NGINX_IMAGE", "oidf-mongo": "MONGO_IMAGE"}


def env_file(path: Path) -> dict[str, str]:
    """A shell file of `NAME=value` lines (pins.env): comments and blank lines skipped, one level
    of surrounding quotes removed. Nothing is evaluated."""
    values = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        name, sep, value = line.partition("=")
        if sep and re.fullmatch(r"[A-Z_][A-Z0-9_]*", name):
            if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
                value = value[1:-1]
            values[name] = value
    return values


def oidf_problems(infrastructure: dict[str, Any], root: Path) -> list[str]:
    """The OIDF suite's images are pins.env's (spec p5/23 C8), once any stack runs one of them."""
    present = [svc for svc in OIDF_IMAGES if svc in infrastructure]
    if not present:
        return []
    path = root / OIDF_PINS
    if not path.is_file():
        return [f"{OIDF_PINS}: missing, but the stacks run {', '.join(present)}"]
    pins = env_file(path)
    problems = []
    for svc, var in OIDF_IMAGES.items():
        want, got = pins.get(var), infrastructure.get(svc)
        if not want:
            problems.append(f"{OIDF_PINS}: no {var} for infrastructure.{svc}")
        elif got != want:
            problems.append(f"infrastructure.{svc}: {got or 'not pinned'}, but {OIDF_PINS} pins {var}={want}: bump compose/oidf.yaml and distribution.yaml with pins.env")
    return problems


def compose_problems(data: dict[str, Any], root: Path) -> list[str]:
    """The compose files run the file's infrastructure images, and read only the image variables
    `env` exports."""
    phase = distribution_phase(data)
    infra, problems = compose_infrastructure(root, phase)
    for svc, image in infra.items():
        pinned = data["infrastructure"].get(svc)
        if pinned != image:
            problems.append(f"infrastructure.{svc}: the compose files run {image}, the file pins {pinned or 'nothing'}")
    for svc in data["infrastructure"]:
        if svc not in infra:
            problems.append(f"infrastructure.{svc}: no compose file runs it")
    exported = {env_name(n) for n in pinned_images(data)}
    for file, services in compose_services(root, phase).items():
        for svc, definition in services.items():
            for var in IMAGE_VAR.findall(str(definition.get("image", ""))):
                if var not in exported:
                    problems.append(f"{file}: services.{svc} reads {var}, which `env` does not export")
    return problems


def check(data: dict[str, Any], sources: Sources, root: Path = ROOT, log=print) -> list[str]:
    """Every way the file can disagree with kn-dev's history, the registries and the stacks."""
    problems = schema_problems(data)
    if problems:
        return problems
    if not is_current(data):
        return ["the multi-repository form (schema 1) is history and is not checked: run pin to write the current form"]
    problems += image_problems(data, sources, root)
    problems += module_problems(data, sources)
    problems += notify_manifest_problems(data, root)
    problems += native_copy_problems(data, root)
    problems += compose_problems(data, root)
    problems += oidf_problems(data["infrastructure"], root)
    problems += conformance_target_problems(data, root)
    want_version = playwright_image_version(data["gate"]["playwright"])
    for path, version in acceptance_playwright(root).items():
        if version.lstrip("=") != want_version:
            problems.append(f"gate.playwright: the image is {want_version}, {path} installs {PLAYWRIGHT} {version}")
    return problems


# --- pin ------------------------------------------------------------------------------------


def parse_sets(items: list[str], flag: str = "--module") -> dict[str, str]:
    sets = {}
    for item in items:
        name, sep, value = item.partition("=")
        if not sep or not name or not value:
            raise SystemExit(f"distribution: {flag} {item!r} is not NAME=VALUE")
        sets[name] = value
    return sets


def image_set(sources: Sources, names: list[str], commit: str) -> tuple[dict[str, str], list[str]]:
    """`({name: digest}, [missing…])` of `<name>:<commit>` for every image."""
    found, missing = {}, []
    for name in names:
        digest, how = sources.digest(repository(name), tag_prefix() + commit)
        if digest:
            found[name] = digest
        elif how == NO_IMAGE:
            missing.append(name)
        else:
            raise Problem(f"{repository(name)}:{tag_prefix()}{commit}: {how}")
    return found, missing


def latest_complete_commit(sources: Sources, names: list[str]) -> tuple[str, dict[str, str]]:
    """The newest first-parent commit of `main` with every image `:<commit>`."""
    for commit in sources.history("main", LOOKBACK):
        found, missing = image_set(sources, names, commit)
        if not missing:
            return commit, found
    raise Problem(f"no commit among the last {LOOKBACK} of main has a complete image set ({', '.join(names)})")


def current_modules(current: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    """The current file's modules, read from either form (the old form listed kn-billing as a
    service with a tag)."""
    if not current:
        return {}
    if is_current(current):
        return {k: dict(v) for k, v in current.get("modules", {}).items()}
    return {k: {"repo": v["repo"], "tag": v["tag"]} for k, v in current.get("services", {}).items() if "tag" in v}


def pin(
    current: dict[str, Any] | None,
    sources: Sources,
    root: Path = ROOT,
    *,
    commit: str | None = None,
    phase: int | None = None,
    modules: dict[str, str] | None = None,
    name: str | None = None,
    version: str | None = None,
    log=print,
) -> dict[str, Any]:
    """The pinned file (always the current form)."""
    if phase is not None and (type(phase) is not int or phase < 1):
        raise Problem("--phase must be a positive integer")
    selected = phase if phase is not None else distribution_phase(current or {})
    names = image_names(root)
    if commit:
        if not SHA.fullmatch(commit):
            raise Problem(f"--commit {commit}: a full commit sha")
        digests, missing = image_set(sources, names, commit)
        if missing:
            raise Problem(f"{commit[:12]} has no complete image set: no {', '.join(missing)} :{tag_prefix()}{commit}")
    else:
        commit, digests = latest_complete_commit(sources, names)
    log(f"distribution: platform {commit}")

    images: dict[str, dict[str, Any]] = {}
    for key in names:
        image = f"{repository(key)}@{digests[key]}"
        built = sources.provenance(image, self_repo())["revision"]
        if built != commit and not sources.is_ancestor(built, commit):
            raise Problem(f"{image}: built from {built}, which is not an ancestor of {commit}")
        images[key] = {"digest": digests[key], "builtFrom": built}
        log(f"distribution: {key} {digests[key]} (built from {built[:12]})")
    if CLI_IMAGE in images:
        images[CLI_IMAGE]["files"] = cli_pin_files(images[CLI_IMAGE], sources)

    # Out-of-tree modules: the image variables the stacks read that no in-tree image provides.
    known = current_modules(current)
    sets = modules or {}
    wanted = [n for n in platform_service_names(root, selected) if n not in images]
    unknown = set(sets) - set(wanted)
    if unknown:
        raise Problem(f"--module names no module the stacks run: {', '.join(sorted(unknown))} (modules: {', '.join(wanted) or 'none'})")
    pinned_modules: dict[str, dict[str, Any]] = {}
    for key in wanted:
        entry = known.get(key, {"repo": default_module_repo(key)})
        tag = sets.get(key) or entry.get("tag")
        if not tag:
            raise Problem(f"modules.{key}: the stacks run it and no tag is known: --module {key}=<tag>")
        peeled = sources.peel(entry["repo"], tag)
        if peeled is None:
            raise Problem(f"{entry['repo']} has no tag {tag}")
        digest, how = sources.digest(module_repository(entry), peeled)
        if not digest:
            raise Problem(f"{module_repository(entry)}:{peeled} ({entry['repo']} {tag}): {how}")
        pinned_modules[key] = {"repo": entry["repo"], "tag": tag, "commit": peeled, "digest": digest}
        log(f"distribution: module {key} {tag} = {peeled[:12]}: {digest}")

    infra, infra_problems = compose_infrastructure(root, selected)
    if infra_problems:
        raise Problem("; ".join(infra_problems))
    infra_problems = oidf_problems(infra, root)
    if infra_problems:
        raise Problem("; ".join(infra_problems))

    gate = (current or {}).get("gate", {})
    versions = {v.lstrip("=") for v in acceptance_playwright(root).values()}
    if len(versions) != 1:
        raise Problem(f"acceptance/ installs {PLAYWRIGHT} {sorted(versions) or 'nowhere'}: one version expected")
    playwright = versions.pop()
    distro = re.search(r":v[^-@]+-(?P<d>[a-z]+)", gate.get("playwright", ""))
    tag = f"v{playwright}-{distro.group('d') if distro else 'noble'}"
    digest, how = sources.digest("mcr.microsoft.com/playwright", tag)
    if not digest:
        raise Problem(f"mcr.microsoft.com/playwright:{tag}: {how}")
    log(f"distribution: playwright {tag}")

    platform: dict[str, Any] = {"commit": commit}
    kept = (current or {}).get("platform", {})
    if version or (kept.get("commit") == commit and kept.get("version")):
        platform["version"] = version or kept["version"]
    return {
        "schema": 2,
        "phase": selected,
        "name": name or (f"phase-{phase}" if phase is not None else None) or (current or {}).get("name") or f"phase-{selected}",
        "platform": platform,
        "images": images,
        "modules": pinned_modules,
        "infrastructure": dict(sorted(infra.items())),
        "gate": {"playwright": f"mcr.microsoft.com/playwright:{tag}@{digest}"},
    }


# --- platform hash --------------------------------------------------------------------------


def platform_hash(data: dict[str, Any], root: Path = ROOT, phase: int = 5) -> str:
    """Spec p6/11 Q1: the SHA-256 (hex) of what phase `phase`'s stacks run on this distribution.

    The canonical document is JSON (sorted keys, separators `,` `:`, UTF-8 unescaped) of
    `{commit, images, modules, infrastructure, playwright}`: `platform.commit`; every image's
    digest by name (one commit pins one in-tree set); the digest of each module whose key a compose
    file through `phase` reads (`platform_service_names`); the pinned image of each infrastructure
    service a compose file through `phase` runs (`compose_infrastructure`); and `gate.playwright`.
    A later phase's modules and infrastructure are left out, so a phase 6 pin and the phase 5 pin
    of the same commit hash the same at phase 5. Both hashes must be taken with the same checkout's
    compose files (`root`). A compose conflict is `check`'s to report: only the services count."""
    if not is_current(data):
        raise Problem("platform-hash reads only the current form (schema 2)")
    read = set(platform_service_names(root, phase))
    ran, _ = compose_infrastructure(root, phase)
    document = {
        "commit": data["platform"]["commit"],
        "images": {name: entry["digest"] for name, entry in data["images"].items()},
        "modules": {name: entry["digest"] for name, entry in data.get("modules", {}).items() if name in read},
        "infrastructure": {svc: image for svc, image in data["infrastructure"].items() if svc in ran},
        "playwright": data["gate"]["playwright"],
    }
    text = json.dumps(document, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


# --- main -----------------------------------------------------------------------------------


def get(data: Any, key: str) -> Any:
    if key == "phase" and isinstance(data, dict):
        return distribution_phase(data)
    for part in key.split("."):
        if not isinstance(data, dict) or part not in data:
            raise SystemExit(f"distribution: no {key}")
        data = data[part]
    return data


def check_gate_phase(distribution: int, gate: int) -> None:
    """A gate phase runs on a distribution of that phase or a later one (an earlier phase's list on
    a later pin, as scripts/gate.sh's preflight), never on an earlier one."""
    if gate > distribution:
        raise Problem(f"gate phase {gate} is above distribution phase {distribution}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("--file", type=Path, default=DEFAULT_FILE)
    sub = parser.add_subparsers(dest="command", required=True)
    p_pin = sub.add_parser("pin", help="write the file")
    p_pin.add_argument("--commit", help="the kn-dev main commit (default: the newest with a complete image set)")
    p_pin.add_argument("--phase", type=int, help="pin this phase's stacks (default: the file's phase)")
    p_pin.add_argument("--module", action="append", default=[], metavar="NAME=TAG")
    p_pin.add_argument("--name")
    p_pin.add_argument("--version", help="platform.version, CalVer YYYY.M.N (release.yml)")
    sub.add_parser("check", help="check the file against kn-dev's history, the registries and the stacks")
    sub.add_parser("env", help="export one <NAME>_IMAGE per image and module")
    p_get = sub.add_parser("get", help="print one value by dotted key")
    p_get.add_argument("key")
    p_stack = sub.add_parser("stack-files", help="print the phase-bound gate compose files")
    p_stack.add_argument("topology", choices=("all-in-one", "split"))
    p_stack.add_argument("--phase", required=True, type=int)
    p_hash = sub.add_parser("platform-hash", help="print the hash of what a phase's stacks run (spec p6/11 Q1)")
    p_hash.add_argument("--phase", type=int, default=5, help="the stacks' phase (default 5)")
    args = parser.parse_args(argv)

    if args.command == "platform-hash":
        try:
            print(platform_hash(load_file(args.file), ROOT, args.phase))
        except Problem as error:
            print(f"distribution: {error}", file=sys.stderr)
            return 1
        return 0

    if args.command == "stack-files":
        try:
            check_gate_phase(distribution_phase(load_file(args.file)), args.phase)
            print("\n".join(gate_stack_files(ROOT, args.topology, args.phase)))
        except Problem as error:
            print(f"distribution: {error}", file=sys.stderr)
            return 1
        return 0
    if args.command == "env":
        try:
            print("\n".join(env_lines(load_file(args.file))))
        except Problem as error:
            print(f"distribution: {error}", file=sys.stderr)
            return 1
        return 0
    if args.command == "get":
        value = get(load_file(args.file), args.key)
        print(json.dumps(value) if isinstance(value, (dict, list)) else value)
        return 0

    def say(line: str) -> None:
        print(line, file=sys.stderr)

    with tempfile.TemporaryDirectory(prefix="kn-distribution-") as tmp:
        cache = Path(os.environ.get("KN_DISTRIBUTION_CACHE") or tmp)
        cache.mkdir(parents=True, exist_ok=True)
        sources = LiveSources(cache)
        try:
            if args.command == "pin":
                current = load_file(args.file) if args.file.exists() else None
                data = pin(current, sources, commit=args.commit, phase=args.phase,
                           modules=parse_sets(args.module), name=args.name, version=args.version, log=say)
                problems = schema_problems(data)
                if problems:
                    raise Problem("; ".join(problems))
                args.file.write_text(dump(data))
                say(f"distribution: wrote {args.file.name} (sha256 {hashlib.sha256(args.file.read_bytes()).hexdigest()})")
                return 0
            problems = check(load_file(args.file), sources, log=say)
        except Problem as e:
            say(f"distribution: {e}")
            return 1
    for problem in problems:
        say(f"distribution: {problem}")
    if problems:
        return 1
    say(f"distribution: {args.file.name} matches kn-dev, the registries and the stacks (sha256 {hashlib.sha256(args.file.read_bytes()).hexdigest()})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
