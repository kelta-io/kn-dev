#!/usr/bin/env python3
"""distribution.yaml: one releasable Kelta Next platform (spec p1/12 → distribution.yaml).

Usage (from the kn-dev root):

    python3 scripts/distribution.py pin [--set NAME=VALUE]... [--name NAME] [--phase N]
    python3 scripts/distribution.py check
    eval "$(python3 scripts/distribution.py env)"
    python3 scripts/distribution.py get gate.playwright
    python3 scripts/distribution.py stack-files <topology> --phase N

Every command takes `--file` (default: distribution.yaml at the repo root).

- **pin** writes the file. Service tags come from `kn/Cargo.toml` at the `kn` commit (both
  topologies run the same code), then from a compose file's git build context (the shell's tag),
  then from the current file; `--set kn-core=v0.19.4` overrides one, `--set kn=<commit>` picks the
  all-in-one commit (default: the newest commit of kn-dev's `main` that has a `kn:<commit>` image;
  `kn.yml` builds one only for commits that change `kn`'s paths). Each tag is peeled to its commit (the repos
  mix annotated and lightweight tags), each image `<name>:<commit>` resolved to its digest, and
  the libraries discovered from the services' manifests at their commits (`Cargo.toml` git
  dependencies and `[patch]`, `package.json` git dependencies), recursively. The infrastructure
  images are the compose files' literal ones; the Playwright image is the version every suite of
  this checkout's `acceptance/` pins, resolved to its digest. The gate's suites are not pinned:
  they are the kn-dev commit the gate runs from (spec ops/acceptance-in-kn-dev). The file keeps
  its phase (`phase`, default 1); `--phase N` writes `phase: N` and `name: phase-N` (unless
  `--name`), and takes the services (one per `KN_<NAME>_IMAGE` variable) and the infrastructure
  from the compose files of phases up to N (spec p3/16 C5): a Phase 3 pin adds kn-notify, the
  clock provider as `postgres`, Mailpit and the GitHub stand-in.
- **check** fails when the file breaks `schemas/distribution.schema.json`; a tag does not peel to
  its commit; an image `<name>:<commit>` does not resolve to its digest; `kn/Cargo.toml` or
  `kn/Cargo.lock` at the `kn` commit names another tag or commit of a kelta-io dependency; two
  manifests name different tags of one library, or a service's manifests name another tag of a
  service (kn-identity links kn-core); the discovered libraries are not the file's; a compose
  file's literal image differs from `infrastructure`, or names an image variable `env` does not
  export; the Playwright image's version differs from `@playwright/test` in a suite of this
  checkout's `acceptance/`; the component catalog the pinned kn-shell generates
  (`catalog/components.json`) differs from the copy the pinned kn-core installs
  (`metadata/system/records/components.json`, spec p2/09 → Releases and skew); the setup copy
  the pinned kn-shell keeps (`mfe/setup/messages/en.json`) differs from the copy the pinned kn-core
  seeds `ui-messages` from (`metadata/ui-messages.en.json`, spec p2/41 → Copy); the module surface
  the pinned kn-shell builds its module facades from (`catalog/module-surface.json`) differs from
  the copy the pinned kn-core checks plans against (`schemas/ui/module-surface.json`, spec p4/08 C12).
- **env** prints `export <NAME>_IMAGE=<image@digest>` for every service (the name upper-cased,
  `-` to `_`): `KN_IMAGE`, `KN_CORE_IMAGE`, … The stacks read platform images only from these.
- **get** prints one value by its dotted key.

Registry digests: `ghcr.io` with the token in GHCR_TOKEN or GITHUB_TOKEN (packages: read), else
`gh auth token`. When the registry refuses the token (no read:packages), the digest is read from
the log of the CI job that pushed `<name>:<commit>` (`gh api`, the `<commit>: digest:` line of the
Image job), and the output says so. Git: `git ls-remote` and shallow fetches of
`https://github.com/<repo>` with whatever credentials git has (CI: the deploy keys' insteadOf).
KN_DISTRIBUTION_CACHE keeps the fetched repos between runs.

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
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterable, Protocol

import yaml

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "schemas" / "distribution.schema.json"
DEFAULT_FILE = ROOT / "distribution.yaml"
OWNER = "kelta-io"
SELF_REPO = f"{OWNER}/kn-dev"
# Spec p4/15 C5: images of a library, listed as services by tag, commit and digest. They are not
# deployables: the conformance stub and the conformance kit are kn-sdk-rust's (spec p4/10 C2), at
# the kn-sdk-rust tag every service builds with, so the kit tests the SDK the modules are built on.
SDK_REPO = f"{OWNER}/kn-sdk-rust"
SDK_IMAGES = ("kn-conformance", "kn-module-stub")
# Spec p5/19 C23: the CLI's files. kn-cli's image serves the `kelta` binaries under /cli/, with a
# manifest naming each target's path, SHA-256 and size and a SHA256SUMS. The service's `files`
# pin each target's digest and size; `pin` reads them from the image's manifest, `check` compares
# the manifest, SHA256SUMS and each binary's own digest with them.
CLI_SERVICE = "kn-cli"
CLI_ROOT = "usr/share/nginx/html/cli/"
CLI_TARGETS = ("darwin-arm64", "linux-arm64", "linux-x64")
GIT_TIMEOUT = 300
HTTP_TIMEOUT = 30
# How far back `pin` looks on kn-dev's main for a commit with a `kn:<commit>` image.
KN_IMAGE_LOOKBACK = 60
PLAYWRIGHT = "@playwright/test"
MANIFESTS = ("Cargo.toml", "Cargo.lock", "package.json", "package-lock.json")
HEADER = """\
# kn-dev/distribution.yaml — one releasable Kelta Next platform (ROADMAP → Repos; spec p1/12).
# Written by `scripts/distribution.py pin`; checked by `scripts/distribution.py check` in CI;
# read by the stacks through `scripts/distribution.py env`. Never edit a digest by hand.
"""
MANIFEST_ACCEPT = ", ".join(
    [
        "application/vnd.oci.image.index.v1+json",
        "application/vnd.oci.image.manifest.v1+json",
        "application/vnd.docker.distribution.manifest.list.v2+json",
        "application/vnd.docker.distribution.manifest.v2+json",
    ]
)

SHA = re.compile(r"^[0-9a-f]{40}$")
DIGEST = re.compile(r"^sha256:[0-9a-f]{64}$")
IMAGE_VAR = re.compile(r"\$\{([A-Za-z0-9_]+)")
# A kelta-io git URL in a manifest: https://github.com/kelta-io/x(.git), ssh://git@github.com/…,
# git@github.com:…, git+https://…, git+ssh://….
GITHUB_URL = re.compile(r"github\.com[:/]+(?P<owner>[A-Za-z0-9-]+)/(?P<repo>[A-Za-z0-9._-]+?)(?:\.git)?(?:[#?/&]|$)")
LOCK_SOURCE = re.compile(r"^git\+(?P<url>[^?#]+)\?(?P<kind>tag|rev|branch)=(?P<ref>[^#]+)#(?P<commit>[0-9a-f]{40})$")


class Problem(Exception):
    """A pin or check that cannot go on: one line for the user."""


# --- the file -------------------------------------------------------------------------------


def load_file(path: Path) -> dict[str, Any]:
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


def env_name(service: str) -> str:
    return re.sub(r"[^A-Z0-9]", "_", service.upper()) + "_IMAGE"


def env_lines(data: dict[str, Any]) -> list[str]:
    if any(not isinstance(service.get("image"), str) or not DIGEST.fullmatch(image_digest(service["image"]))
           for service in data["services"].values()):
        raise Problem("env requires immutable digest-pinned service images")
    return [f"export {env_name(name)}={shlex.quote(s['image'])}" for name, s in data["services"].items()]


def image_name(image: str) -> str:
    """`ghcr.io/kelta-io/kn@sha256:…` → `ghcr.io/kelta-io/kn`."""
    return image.split("@", 1)[0]


def image_digest(image: str) -> str:
    return image.split("@", 1)[1] if "@" in image else ""


def _scalar(value: Any) -> str:
    """A plain scalar when YAML reads it back as the same string (a sha of digits it would not);
    an integer (an Actions run or artifact id) as itself."""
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
    """The file's text: one flow mapping per entry, keys aligned, as the spec writes it."""
    if data.get("mode") == "source-candidate":
        return "# Unreleased exact-source candidate; requires verified publisher artifacts.\n" + yaml.safe_dump(data, sort_keys=False)
    out = [HEADER, f"schema: {data['schema']}"]
    if "phase" in data:
        out.append(f"phase: {data['phase']}")
    out.append(f"name: {data['name']}")

    def section(key: str, comment: str, entries: dict[str, Any]) -> None:
        out.append(f"{key}:{' ' * max(1, 28 - len(key))}# {comment}")
        width = max((len(k) for k in entries), default=0) + 1
        for name, entry in entries.items():
            value = _flow(entry) if isinstance(entry, dict) else _scalar(entry)
            out.append(f"  {(name + ':').ljust(width)} {value}")

    section("services", "deployables: tag, commit, image by digest", data["services"])
    section("libraries", "every kelta-io git dependency of a service, discovered by `pin`", data["libraries"])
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
    url: str = ""  # Declared Cargo Git URL, retained for candidate SourceID verification.


def _repo_of(url: str) -> str | None:
    m = GITHUB_URL.search(url)
    if not m or m.group("owner") != OWNER:
        return None
    return f"{OWNER}/{m.group('repo')}"


def _cargo_tables(doc: dict[str, Any]) -> Iterable[dict[str, Any]]:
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
            deps.append(Dep(repo, kind, str(spec.get(kind, "")), where, spec["git"]))
    return deps


def npm_deps(text: str, where: str) -> list[Dep]:
    """Every kelta-io git dependency of a package.json (`…#<ref>&path:…` and `github:` forms)."""
    doc = json.loads(text)
    deps = []
    for key in ("dependencies", "devDependencies", "optionalDependencies", "peerDependencies"):
        for spec in (doc.get(key) or {}).values():
            if not isinstance(spec, str):
                continue
            if spec.startswith("github:"):
                spec = "https://github.com/" + spec[len("github:") :]
            repo = _repo_of(spec)
            if repo is None:
                continue
            ref = spec.split("#", 1)[1] if "#" in spec else ""
            ref = ref.split("&", 1)[0]
            if ref.startswith("semver:"):
                deps.append(Dep(repo, "range", ref, where))
            elif SHA.fullmatch(ref):
                deps.append(Dep(repo, "rev", ref, where))
            elif ref:
                deps.append(Dep(repo, "tag", ref, where))
            else:
                deps.append(Dep(repo, "none", "", where))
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
    """Historical release files are phase1; source candidates default to their phase2 gate."""
    phase = data.get("phase", 2 if data.get("mode") == "source-candidate" else 1)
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
    """The platform services a phase's stacks run: one per image variable `KN_<NAME>_IMAGE` a
    compose file through that phase reads (`kn` for `KN_IMAGE`), sorted."""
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


def gate_stack_files(root: Path, topology: str, phase: int) -> list[str]:
    """One ordered gate stack, cumulative overlays, with no missing phase2 fallback.

    Each phase m >= 2 adds its shared overlay, the split overlay (split), and its gate overlay
    last. From phase 3 (spec p3/16 C4) the phase's test overlay joins before its gate overlay:
    `compose.p<m>.test.yaml` (all-in-one) or `compose.split.p<m>.test.yaml` (split), so a test
    service such as the GitHub stand-in runs in the gate and never in a dev stack. Phase 2's
    overlays are required; a later phase's are each optional. A split stack layers
    `compose.split.p<m>.gate.yaml` in place of the shared gate overlay when it exists (spec p4/01
    C24: a gate overlay that changes a service only one topology runs). Every overlay present
    declares `x-kn-phase: m`."""
    if topology not in ("all-in-one", "split") or type(phase) is not int or phase < 1:
        raise Problem("gate stack requires a known topology and positive phase")
    prefix = "compose" if topology == "all-in-one" else "compose.split"
    files = [f"{prefix}.yaml", f"{prefix}.test.yaml", f"{prefix}.gate.yaml"]
    for minimum in range(2, phase + 1):
        overlays = [f"compose.p{minimum}.yaml"]
        if topology == "split":
            overlays.append(f"compose.split.p{minimum}.yaml")
        if minimum >= 3:
            overlays.append(f"{prefix}.p{minimum}.test.yaml")
        gate = f"compose.p{minimum}.gate.yaml"
        if topology == "split" and minimum >= 3 and (root / f"compose.split.p{minimum}.gate.yaml").exists():
            gate = f"compose.split.p{minimum}.gate.yaml"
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
    return images, problems


def compose_build_refs(root: Path, phase: int = 1) -> dict[str, str]:
    """`{repo: default ref}` of every git build context (`…/<repo>.git#${VAR:-<ref>}`)."""
    refs = {}
    for services in compose_services(root, phase).values():
        for service in services.values():
            build = service.get("build")
            context = build.get("context") if isinstance(build, dict) else build
            if not isinstance(context, str) or "#" not in context:
                continue
            repo = _repo_of(context)
            if repo is None:
                continue
            ref = context.split("#", 1)[1]
            m = re.fullmatch(r"\$\{[A-Z0-9_]+:-(?P<ref>[^}]+)\}", ref)
            refs[repo] = m.group("ref") if m else ref
    return refs


# --- sources: git, registries ---------------------------------------------------------------


class Sources(Protocol):
    def peel(self, repo: str, tag: str) -> str | None: ...
    def tags_at(self, repo: str, commit: str) -> list[str]: ...
    def branch(self, repo: str, branch: str) -> str | None: ...
    def files(self, repo: str, commit: str) -> list[str]: ...
    def read(self, repo: str, commit: str, path: str) -> str | None: ...
    def history(self, repo: str, branch: str, limit: int) -> list[str]: ...
    def digest(self, name: str, ref: str, repo: str | None = None) -> tuple[str | None, str]: ...
    def image_files(self, image: str, prefix: str) -> dict[str, ImageFile]: ...


@dataclass(frozen=True)
class ImageFile:
    """A regular file of an image's linux/amd64 filesystem: its digest, its size and, when it is
    small, its text."""

    sha256: str
    size: int
    text: str | None = None


# What `digest` says when the image does not exist.
NO_IMAGE = "no such image"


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


def parse_tags(text: str) -> dict[str, str]:
    """`git ls-remote --tags` as `{tag: commit}`: each annotated tag's peeled commit, else its own."""
    direct: dict[str, str] = {}
    peeled: dict[str, str] = {}
    for line in text.splitlines():
        sha, _, ref = line.partition("\t")
        if not ref.startswith("refs/tags/"):
            continue
        name = ref.removeprefix("refs/tags/")
        if name.endswith("^{}"):
            peeled[name.removesuffix("^{}")] = sha
        else:
            direct[name] = sha
    return {name: peeled.get(name, sha) for name, sha in direct.items()}


def _run(args: list[str], cwd: Path | None = None, check: bool = True) -> subprocess.CompletedProcess[str]:
    try:
        return subprocess.run(args, cwd=cwd, check=check, capture_output=True, text=True, timeout=GIT_TIMEOUT)
    except subprocess.CalledProcessError as e:
        lines = e.stderr.strip().splitlines()
        # The last line is often generic ("and the repository exists."); keep the cause above it.
        last = " | ".join(line.strip() for line in lines[-4:] if line.strip()) if lines else str(e)
        raise Problem(f"{' '.join(args[:3])} …: {last}") from None
    except subprocess.TimeoutExpired:
        raise Problem(f"{' '.join(args[:3])} … timed out after {GIT_TIMEOUT}s") from None


class LiveSources:
    """Git over https://github.com (with whatever credentials git has), registries over HTTPS."""

    def __init__(self, cache: Path, root: Path = ROOT) -> None:
        self.cache = cache
        self.root = root
        self._peeled: dict[tuple[str, str], str | None] = {}
        self._tags: dict[str, dict[str, str]] = {}
        self._token_read = False
        self._token: str | None = None
        self._candidate_metadata: dict[tuple[str, str, str], str] = {}
        self._candidate_ci: dict[tuple[str, str, str], dict] = {}

    def url(self, repo: str) -> str:
        return f"https://github.com/{repo}"

    def peel(self, repo: str, tag: str) -> str | None:
        if (repo, tag) not in self._peeled:
            out = _run(["git", "ls-remote", self.url(repo), f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}"]).stdout
            self._peeled[(repo, tag)] = parse_ls_remote(out, tag)
        return self._peeled[(repo, tag)]

    def tags_at(self, repo: str, commit: str) -> list[str]:
        if repo not in self._tags:
            self._tags[repo] = parse_tags(_run(["git", "ls-remote", "--tags", self.url(repo)]).stdout)
        return sorted(tag for tag, at in self._tags[repo].items() if at == commit)

    def branch(self, repo: str, branch: str) -> str | None:
        out = _run(["git", "ls-remote", self.url(repo), f"refs/heads/{branch}"]).stdout.split()
        return out[0] if out else None

    def _has(self, git_dir: Path, commit: str) -> bool:
        return _run(["git", "cat-file", "-e", f"{commit}^{{commit}}"], cwd=git_dir, check=False).returncode == 0

    def _git_dir(self, repo: str, commit: str) -> Path:
        if repo == SELF_REPO and self._has(self.root, commit):
            return self.root
        git_dir = self.cache / (repo.replace("/", "__") + ".git")
        if not git_dir.exists():
            _run(["git", "init", "-q", "--bare", str(git_dir)])
        if not self._has(git_dir, commit):
            self._fetch(repo, commit, git_dir)
        return git_dir

    FETCH_ATTEMPTS = 8
    FETCH_BACKOFF = (2, 4, 8, 8, 8, 8, 8)

    def _fetch(self, repo: str, commit: str, git_dir: Path) -> None:
        """Fetch one exact commit. A deploy key's SSH connection is refused intermittently under
        CI load (measured: roughly half of the connections to one key answer "Permission denied
        (publickey)"; the next one succeeds), so retry with a bounded backoff; any other failure, and the last attempt, is raised at once."""
        for attempt in range(self.FETCH_ATTEMPTS):
            try:
                _run(["git", "fetch", "-q", "--depth", "1", self.url(repo), commit], cwd=git_dir)
                return
            except Problem as e:
                transient = "Could not read from remote repository" in str(e)
                if not transient or attempt == self.FETCH_ATTEMPTS - 1:
                    # Name the repository and commit (public identifiers) so a key gap is findable.
                    raise Problem(f"fetching {repo}@{commit[:12]} failed: {e}") from None
                time.sleep(self.FETCH_BACKOFF[attempt])

    def files(self, repo: str, commit: str) -> list[str]:
        return _run(["git", "ls-tree", "-r", "--name-only", commit], cwd=self._git_dir(repo, commit)).stdout.splitlines()

    def read(self, repo: str, commit: str, path: str) -> str | None:
        done = _run(["git", "show", f"{commit}:{path}"], cwd=self._git_dir(repo, commit), check=False)
        return done.stdout if done.returncode == 0 else None

    def history(self, repo: str, branch: str, limit: int) -> list[str]:
        if repo == SELF_REPO:
            ref = f"origin/{branch}"
            if _run(["git", "rev-parse", "-q", "--verify", ref], cwd=self.root, check=False).returncode == 0:
                return _run(["git", "rev-list", "--first-parent", "-n", str(limit), ref], cwd=self.root).stdout.split()
        head = self.branch(repo, branch)
        if head is None:
            return []
        git_dir = self.cache / (repo.replace("/", "__") + ".git")
        if not git_dir.exists():
            _run(["git", "init", "-q", "--bare", str(git_dir)])
        _run(["git", "fetch", "-q", "--depth", str(limit), self.url(repo), head], cwd=git_dir)
        return _run(["git", "rev-list", "--first-parent", "-n", str(limit), head], cwd=git_dir).stdout.split()

    # -- registries --

    def _user_token(self) -> str | None:
        if not self._token_read:
            self._token_read = True
            self._token = os.environ.get("GHCR_TOKEN") or os.environ.get("GITHUB_TOKEN")
            if not self._token and shutil.which("gh"):
                done = subprocess.run(["gh", "auth", "token"], capture_output=True, text=True, timeout=30)
                self._token = done.stdout.strip() if done.returncode == 0 else None
        return self._token or None

    def _registry(self, name: str, ref: str) -> tuple[str | None, int]:
        """`(digest, status)` of `<name>:<ref>`: HEAD of the manifest, with a bearer token on 401."""
        host, _, path = name.partition("/")
        url = f"https://{host}/v2/{path}/manifests/{ref}"
        headers = {"Accept": MANIFEST_ACCEPT}
        for _ in range(2):
            request = urllib.request.Request(url, method="HEAD", headers=headers)
            try:
                with urllib.request.urlopen(request, timeout=HTTP_TIMEOUT) as response:
                    return response.headers.get("Docker-Content-Digest"), response.status
            except urllib.error.HTTPError as e:
                challenge = e.headers.get("WWW-Authenticate", "")
                if e.code != 401 or "Authorization" in headers or not challenge.lower().startswith("bearer"):
                    return None, e.code
                params = dict(re.findall(r'(\w+)="([^"]*)"', challenge))
                query = urllib.parse.urlencode({k: v for k, v in params.items() if k in ("service", "scope")})
                token_request = urllib.request.Request(f"{params.get('realm', '')}?{query}")
                user_token = self._user_token() if host == "ghcr.io" else None
                if user_token:
                    basic = base64.b64encode(f"x:{user_token}".encode()).decode()
                    token_request.add_header("Authorization", f"Basic {basic}")
                try:
                    with urllib.request.urlopen(token_request, timeout=HTTP_TIMEOUT) as response:
                        body = json.load(response)
                except urllib.error.HTTPError as e2:
                    return None, e2.code
                headers["Authorization"] = f"Bearer {body.get('token') or body.get('access_token')}"
            except urllib.error.URLError as e:
                raise Problem(f"{host}: {e.reason}") from None
        return None, 401

    def _from_ci_log(self, repo: str, commit: str, name: str) -> tuple[str | None, bool]:
        """The digest `repo`'s CI Image job printed when it pushed `name:<commit>`, and whether the
        runs could be read at all (`gh api`; the job's `<commit>: digest: sha256:…` line). A
        repository can push several images from one commit (kn-sdk-rust's stub and conformance
        kit), so only a job whose log names `name` counts."""
        if not shutil.which("gh"):
            return None, False

        def api(path: str) -> Any:
            done = subprocess.run(["gh", "api", path], capture_output=True, text=True, timeout=120)
            return done.stdout if done.returncode == 0 else None

        runs = api(f"repos/{repo}/actions/runs?head_sha={commit}&event=push&per_page=30")
        if runs is None:
            return None, False
        for run in json.loads(runs).get("workflow_runs", []):
            jobs = json.loads(api(f"repos/{repo}/actions/runs/{run['id']}/jobs?per_page=100") or "{}")
            for job in jobs.get("jobs", []):
                if not job["name"].endswith("Image") or job.get("conclusion") != "success":
                    continue
                log = api(f"repos/{repo}/actions/jobs/{job['id']}/logs") or ""
                if not re.search(rf"{re.escape(name)}(?![\w.-])", log):
                    continue
                m = re.search(rf"\s{commit}: digest: (sha256:[0-9a-f]{{64}}) size:", log)
                if m:
                    return m.group(1), True
        return None, True

    def digest(self, name: str, ref: str, repo: str | None = None) -> tuple[str | None, str]:
        """`(digest, how)`: from the registry; when ghcr.io refuses the token, from the log of the
        CI job that pushed `:<commit>` (`repo` names it)."""
        digest, status = self._registry(name, ref)
        if digest:
            return digest, "registry"
        if status == 404:
            return None, NO_IMAGE
        refused = f"{name.partition('/')[0]} answered {status}"
        if status in (401, 403) and name.startswith("ghcr.io/") and repo and SHA.match(ref):
            refused += ": the token cannot read the package (read:packages; in CI, packages: read)"
            from_log, readable = self._from_ci_log(repo, ref, name)
            if from_log:
                return from_log, f"the CI log of {repo}'s Image job ({refused})"
            if readable:
                return None, NO_IMAGE
        return None, refused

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
                params = dict(re.findall(r'(\w+)="([^"]*)"', challenge))
                query = urllib.parse.urlencode({k: v for k, v in params.items() if k in ("service", "scope")})
                token_request = urllib.request.Request(f"{params.get('realm', '')}?{query}")
                user_token = self._user_token() if host == "ghcr.io" else None
                if user_token:
                    basic = base64.b64encode(f"x:{user_token}".encode()).decode()
                    token_request.add_header("Authorization", f"Basic {basic}")
                with urllib.request.urlopen(token_request, timeout=HTTP_TIMEOUT) as response:
                    body = json.load(response)
                headers["Authorization"] = f"Bearer {body.get('token') or body.get('access_token')}"
            except urllib.error.URLError as e:
                raise Problem(f"{host}: {e.reason}") from None
        raise Problem(f"{name}/{kind}/{ref}: the registry refused the token")

    def image_files(self, image: str, prefix: str) -> dict[str, ImageFile]:
        """Every regular file under `prefix` in the linux/amd64 filesystem of `image` (by digest),
        each hashed as it streams from its layer; a later layer replaces or deletes (whiteout) an
        earlier layer's file."""
        name, digest = image_name(image), image_digest(image)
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

    def image_provenance(self, image: str, repo: str, commit: str, platform: str) -> dict[str, Any]:
        """Candidate-only immutable platform evidence; never use the released log fallback."""
        from candidate_images import verify
        from candidate_registry import Registry

        registry = Registry(image_name(image), self._user_token())
        return verify(registry.fetch, image, repo, commit, platform)

    def _candidate_actions(self, repo: str):
        from candidate_actions import Actions

        token = os.environ.get("KN_GATE_GH_TOKEN") or os.environ.get("GITHUB_TOKEN") or self._user_token()
        return Actions(repo, token)

    def candidate_ci(self, repo: str, commit: str, runtime: str) -> dict:
        key = (repo, commit, runtime)
        if key not in self._candidate_ci:
            client = self._candidate_actions(repo)
            history = client.main_history(commit)
            jobs = {"ci / Rust"} if runtime == "rust" else {"ci / TypeScript"}
            if runtime == "typescript-browser":
                jobs.add("ci / Browser")
            workflow = ".github/workflows/kn.yml" if repo == SELF_REPO else ".github/workflows/ci.yml"
            proof = client.verify(commit, jobs, workflow)
            proof["main_history"] = history
            self._candidate_ci[key] = proof
        return self._candidate_ci[key]

    def candidate_artifact(self, kind: str, repo: str, commit: str, run_id: int, artifact_id: int):
        from candidate_artifacts import Artifacts

        return Artifacts(self._candidate_actions(repo)).read(kind, commit, run_id, artifact_id)

    def cargo_metadata(self, repo: str, commit: str, manifest: str) -> str:
        from candidate_metadata import command, verify

        key = (repo, commit, manifest)
        if key not in self._candidate_metadata:
            with tempfile.TemporaryDirectory(prefix="kn-source-metadata-") as temporary:
                checkout = Path(temporary) / "source"
                # Cached repos can be shallow and have only FETCH_HEAD, with no branch
                # refs. A shared clone can silently omit their tree objects; fetch the
                # exact object explicitly into an independent temporary repository.
                _run(["git", "init", "-q", str(checkout)])
                cached = self._git_dir(repo, commit).resolve().as_uri()
                _run(["git", "-c", "protocol.file.allow=always", "fetch", "-q", "--depth", "1", cached, commit], cwd=checkout)
                _run(["git", "checkout", "-q", "--detach", commit], cwd=checkout)
                document = []

                def capture(args, cwd):
                    output = command(args, cwd)
                    if args[0] == "cargo":
                        document.append(output)
                    return output

                verify(checkout, commit, manifest, run=capture)
                self._candidate_metadata[key] = document[0]
        return self._candidate_metadata[key]


# --- discovery ------------------------------------------------------------------------------


@dataclass
class Discovery:
    libraries: dict[str, dict[str, Any]] = field(default_factory=dict)
    problems: list[str] = field(default_factory=list)
    conflicts: bool = False


def _manifest_paths(files: list[str], prefix: str) -> list[str]:
    keep = []
    for path in files:
        if prefix and not path.startswith(prefix.rstrip("/") + "/"):
            continue
        parts = path.split("/")
        if parts[-1] not in ("Cargo.toml", "package.json") or "node_modules" in parts:
            continue
        keep.append(path)
    return keep


def manifest_deps(sources: Sources, repo: str, commit: str, ref: str, prefix: str = "") -> list[Dep]:
    deps = []
    for path in _manifest_paths(sources.files(repo, commit), prefix):
        text = sources.read(repo, commit, path) or ""
        where = f"{repo.split('/')[1]}@{ref}:{path}"
        try:
            deps += cargo_deps(text, where) if path.endswith("Cargo.toml") else npm_deps(text, where)
        except (tomllib.TOMLDecodeError, json.JSONDecodeError) as e:
            raise Problem(f"{where}: {e}") from None
    return deps


def discover(services: dict[str, dict[str, Any]], sources: Sources, *, source_candidate: bool = False) -> Discovery:
    """The libraries the services build with (their manifests' kelta-io git dependencies, and
    those libraries' own, recursively), and every disagreement: a dependency not pinned by tag,
    two tags of one library, a service named at a tag other than its own (kn-identity links
    kn-core: the kn-core it links is the kn-core service)."""
    if source_candidate:
        # Import here to keep the released path independent and its historic checks strict.
        from candidate_sources import inspect

        graph = inspect(services, sources)
        return Discovery(graph.libraries, graph.problems, bool(graph.problems))
    found = Discovery()
    # An SDK image is the library's: its repo stays a library, which sdk_image_problems compares.
    service_repos = {s["repo"]: (name, s) for name, s in services.items() if name not in SDK_IMAGES}
    tags: dict[str, dict[str, list[str]]] = {}
    commits: dict[tuple[str, str], str | None] = {}
    visited: set[tuple[str, str, str]] = set()

    def visit(repo: str, commit: str, ref: str, prefix: str) -> None:
        if (repo, commit, prefix) in visited:
            return
        visited.add((repo, commit, prefix))
        for dep in manifest_deps(sources, repo, commit, ref, prefix):
            if dep.repo == repo:
                continue
            if dep.kind == "rev" and SHA.fullmatch(dep.ref):
                # A full commit is a tag when exactly one tag of the repo peels to it (kn-shell
                # names kn-sdk-web by the commit of a release): the distribution records the tag.
                at = sources.tags_at(dep.repo, dep.ref)
                if len(at) != 1:
                    found.problems.append(
                        f"{dep.where} names {dep.repo} by rev {dep.ref!r}, which "
                        + (f"{len(at)} tags name: {', '.join(at)}" if at else "no tag names")
                    )
                    continue
                dep = Dep(dep.repo, "tag", at[0], dep.where, dep.url)
            if dep.kind != "tag":
                found.problems.append(f"{dep.where} names {dep.repo} by {dep.kind} {dep.ref!r}, not a tag")
                continue
            if dep.repo in service_repos:
                name, service = service_repos[dep.repo]
                if service.get("tag") != dep.ref:
                    found.problems.append(
                        f"{dep.where} names {dep.repo} {dep.ref}, but the service {name} is {service.get('tag') or 'untagged'}"
                    )
                continue
            tags.setdefault(dep.repo, {}).setdefault(dep.ref, []).append(dep.where)
            key = (dep.repo, dep.ref)
            if key not in commits:
                commits[key] = sources.peel(dep.repo, dep.ref)
                if commits[key] is None:
                    found.problems.append(f"{dep.where} names {dep.repo} {dep.ref}, which is not a tag of it")
            if commits[key]:
                visit(dep.repo, commits[key], dep.ref, "")

    for name, service in services.items():
        if name in SDK_IMAGES:
            continue
        visit(service["repo"], service["commit"], service.get("tag") or service["commit"][:12], service.get("path", ""))
    for repo in sorted(tags):
        if len(tags[repo]) > 1:
            found.conflicts = True
            listed = "; ".join(
                f"{tag} by {', '.join(sorted({w.split(':')[0] for w in where}))}" for tag, where in sorted(tags[repo].items())
            )
            found.problems.append(f"{repo} is pinned at {len(tags[repo])} tags: {listed}")
            continue
        tag = next(iter(tags[repo]))
        if commits[(repo, tag)]:
            found.libraries[repo.split("/")[1]] = {"repo": repo, "tag": tag, "commit": commits[(repo, tag)]}
    return found


# --- check ----------------------------------------------------------------------------------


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


def check(data: dict[str, Any], sources: Sources, root: Path = ROOT, log=print) -> list[str]:
    """Every way the file can disagree with the repos, the registries and the stacks."""
    problems = schema_problems(data)
    if problems:
        return problems
    if data.get("mode") == "source-candidate":
        from candidate_distribution import check as check_candidate

        return check_candidate(data, sources, root)
    services = data["services"]

    for name, service in services.items():
        if "tag" in service:
            commit = sources.peel(service["repo"], service["tag"])
            if commit != service["commit"]:
                problems.append(f"services.{name}: {service['repo']} {service['tag']} is {commit or 'not a tag'}, not {service['commit']}")
        repository = image_name(service["image"])
        digest, how = sources.digest(repository, service["commit"], service["repo"])
        if digest != image_digest(service["image"]):
            problems.append(f"services.{name}: {repository}:{service['commit']} is {digest or 'unresolved'} ({how}), not {image_digest(service['image'])}")
        elif how != "registry":
            log(f"distribution: services.{name}: digest from {how}")

    for name, library in data["libraries"].items():
        commit = sources.peel(library["repo"], library["tag"])
        if commit != library["commit"]:
            problems.append(f"libraries.{name}: {library['repo']} {library['tag']} is {commit or 'not a tag'}, not {library['commit']}")

    found = discover(services, sources)
    problems += found.problems
    if not found.conflicts:
        want = {k: v["tag"] for k, v in found.libraries.items()}
        have = {k: v["tag"] for k, v in data["libraries"].items()}
        if want != have:
            problems.append(f"libraries: the services build with {want or 'none'}, the file lists {have or 'none'}: run pin")

    if distribution_phase(data) >= 2 and "nodeSdk" not in data["gate"]:
        problems.append(
            f"gate.nodeSdk: a phase {distribution_phase(data)} distribution names kn-sdk-web's Node candidate "
            "artifact for the installed-package probe: pin --node-artifact RUN_ID:ARTIFACT_ID"
        )
    problems += build_pin_problems(data, sources)
    problems += sdk_image_problems(data)
    problems += notify_manifest_problems(data, root)
    problems += catalog_problems(data, sources)
    problems += messages_problems(data, sources)
    problems += surface_problems(data, sources)
    problems += compose_problems(data, root)
    problems += cli_files_problems(data, sources)

    want_version = playwright_image_version(data["gate"]["playwright"])
    for path, version in acceptance_playwright(root).items():
        if version.lstrip("=") != want_version:
            problems.append(f"gate.playwright: the image is {want_version}, {path} installs {PLAYWRIGHT} {version}")
    return problems


def build_pin_problems(data: dict[str, Any], sources: Sources) -> list[str]:
    """A service built from a folder of its repo (kn: kn/ of kn-dev) pins exactly the file's tags
    in its Cargo.toml and package.json files, and its Cargo.lock locks the file's commits."""
    problems = []
    pinned = {s["repo"]: (s.get("tag"), s["commit"]) for s in [*data["services"].values(), *data["libraries"].values()]}
    for name, service in data["services"].items():
        prefix = service.get("path", "")
        if not prefix:
            continue
        commit = service["commit"]
        for dep in manifest_deps(sources, service["repo"], commit, commit[:12], prefix):
            tag, _ = pinned.get(dep.repo, (None, None))
            if dep.kind != "tag" or dep.ref != tag:
                problems.append(f"services.{name}: {dep.where} names {dep.repo} {dep.kind} {dep.ref}, the file {tag or 'nothing'}")
        lock = sources.read(service["repo"], commit, f"{prefix.rstrip('/')}/Cargo.lock") or ""
        for repo, kind, ref, locked in lock_sources(lock):
            tag, want = pinned.get(repo, (None, None))
            if kind != "tag" or ref != tag or locked != want:
                problems.append(
                    f"services.{name}: {prefix}/Cargo.lock locks {repo} {kind} {ref} at {locked}, the file has {tag or 'nothing'} at {want or 'nothing'}"
                )
    return problems


def sdk_image_problems(data: dict[str, Any]) -> list[str]:
    """Spec p4/15 C5: the conformance stub and kit are kn-sdk-rust's images, at the kn-sdk-rust tag
    the services build with."""
    problems = []
    library = data["libraries"].get(SDK_REPO.split("/")[1])
    for name in SDK_IMAGES:
        service = data["services"].get(name)
        if service is None:
            continue
        if service["repo"] != SDK_REPO:
            problems.append(f"services.{name}: an image of {SDK_REPO}, not of {service['repo']}")
        elif library is None:
            problems.append(f"services.{name}: no service builds with {SDK_REPO}, so its tag has nothing to match")
        elif (service.get("tag"), service["commit"]) != (library["tag"], library["commit"]):
            problems.append(
                f"services.{name}: {SDK_REPO} {service.get('tag')}, but the services build with {library['tag']}: "
                "the kit must test the SDK the modules are built on"
            )
    return problems


# Spec p4/15 C6: the conformance probe's copy of kn-notify's manifest (a native module serves none).
NOTIFY_MANIFEST = Path("acceptance/modules/conformance/inputs/kn-notify/kn-module.json")


def notify_manifest_problems(data: dict[str, Any], root: Path) -> list[str]:
    """Spec p4/15 C6: the kit tests the kn-notify version the distribution pins, so the probe's copy
    of its manifest carries the pinned tag's version."""
    service = data["services"].get("kn-notify")
    path = root / NOTIFY_MANIFEST
    if distribution_phase(data) < 4 or service is None or not path.is_file():
        return []
    try:
        version = json.loads(path.read_text(encoding="utf-8")).get("version")
    except (json.JSONDecodeError, AttributeError):
        return [f"{NOTIFY_MANIFEST}: not a JSON manifest"]
    tag = service.get("tag") or ""
    if version != tag.removeprefix("v"):
        return [
            f"{NOTIFY_MANIFEST}: version {version}, but kn-notify is pinned at {tag}: copy "
            "crates/kn-notify/module/kn-module.json and kn-package.json from that tag"
        ]
    return []


# The component catalog (spec p2/09 → Releases and skew): kn-shell generates it, kn-core installs
# a byte-equal copy as its `components` records.
SHELL_CATALOG = ("kn-shell", "catalog/components.json")
CORE_CATALOG = ("kn-core", "metadata/system/records/components.json")


def _catalog_entries(text: str) -> dict[str, Any]:
    try:
        doc = json.loads(text)
    except json.JSONDecodeError:
        return {}
    records = doc.get("records") if isinstance(doc, dict) else None
    return {r["key"]: r for r in records or [] if isinstance(r, dict) and isinstance(r.get("key"), str)}


def catalog_problems(data: dict[str, Any], sources: Sources) -> list[str]:
    """The pinned kn-shell's catalog equals, byte for byte, the one the pinned kn-core installs.
    Neither having one (before spec p2/09) passes; one without the other fails."""
    services = data["services"]
    found = {}
    for name, path in (SHELL_CATALOG, CORE_CATALOG):
        if name not in services:
            return []
        service = services[name]
        found[name] = (f"{name} {service.get('tag') or service['commit'][:12]} {path}", sources.read(service["repo"], service["commit"], path))
    (shell_where, shell), (core_where, core) = found[SHELL_CATALOG[0]], found[CORE_CATALOG[0]]
    if shell == core:
        return []
    if shell is None or core is None:
        missing, present = (shell_where, core_where) if shell is None else (core_where, shell_where)
        return [f"catalog: {present} exists, {missing} does not: pin a kn-shell and a kn-core of one catalog"]
    a, b = _catalog_entries(shell), _catalog_entries(core)
    keys = sorted(k for k in a.keys() | b.keys() if a.get(k) != b.get(k))
    named = ", ".join(keys) if keys else "no key (the bytes differ)"
    return [f"catalog: {shell_where} differs from {core_where}: {named}; copy the shell's catalog to kn-protocol and kn-core"]


# The setup copy (spec p2/41 → Copy, Source of the seed): kn-shell keeps `en.json` beside the blocks
# that use its keys, and kn-core seeds `ui-messages` from a byte-equal copy.
SHELL_MESSAGES = ("kn-shell", "mfe/setup/messages/en.json")
CORE_MESSAGES = ("kn-core", "metadata/ui-messages.en.json")


def _message_keys(text: str) -> dict[str, Any]:
    try:
        doc = json.loads(text)
    except json.JSONDecodeError:
        return {}
    return doc if isinstance(doc, dict) else {}


def messages_problems(data: dict[str, Any], sources: Sources) -> list[str]:
    """The pinned kn-shell's setup copy equals, byte for byte, the one the pinned kn-core seeds.
    Neither having one (before spec p2/41) passes; one without the other fails."""
    services = data["services"]
    found = {}
    for name, path in (SHELL_MESSAGES, CORE_MESSAGES):
        if name not in services:
            return []
        service = services[name]
        found[name] = (f"{name} {service.get('tag') or service['commit'][:12]} {path}", sources.read(service["repo"], service["commit"], path))
    (shell_where, shell), (core_where, core) = found[SHELL_MESSAGES[0]], found[CORE_MESSAGES[0]]
    if shell == core:
        return []
    if shell is None or core is None:
        missing, present = (shell_where, core_where) if shell is None else (core_where, shell_where)
        return [f"messages: {present} exists, {missing} does not: pin a kn-shell and a kn-core of one setup copy"]
    a, b = _message_keys(shell), _message_keys(core)
    keys = sorted(k for k in a.keys() | b.keys() if a.get(k) != b.get(k))
    named = ", ".join(keys[:10]) + (f" and {len(keys) - 10} more" if len(keys) > 10 else "") if keys else "no key (the bytes differ)"
    return [f"messages: {shell_where} differs from {core_where}: {named}; vendor the shell's en.json into kn-core"]


# The module surface (spec p4/08 C12): kn-protocol's `ui/module-surface.json`, vendored by kn-shell
# (its module facades and loader) and kn-core (the `ui` contributor's plan checks), byte-equal.
SHELL_SURFACE = ("kn-shell", "catalog/module-surface.json")
CORE_SURFACE = ("kn-core", "schemas/ui/module-surface.json")


def _surface_specifiers(text: str) -> dict[str, Any]:
    try:
        doc = json.loads(text)
    except json.JSONDecodeError:
        return {}
    specifiers = doc.get("specifiers") if isinstance(doc, dict) else None
    return specifiers if isinstance(specifiers, dict) else {}


def surface_problems(data: dict[str, Any], sources: Sources) -> list[str]:
    """The pinned kn-shell's module surface equals, byte for byte, the one the pinned kn-core checks
    plans against. Neither having one (before spec p4/08) passes; one without the other fails."""
    services = data["services"]
    found = {}
    for name, path in (SHELL_SURFACE, CORE_SURFACE):
        if name not in services:
            return []
        service = services[name]
        found[name] = (f"{name} {service.get('tag') or service['commit'][:12]} {path}", sources.read(service["repo"], service["commit"], path))
    (shell_where, shell), (core_where, core) = found[SHELL_SURFACE[0]], found[CORE_SURFACE[0]]
    if shell == core:
        return []
    if shell is None or core is None:
        missing, present = (shell_where, core_where) if shell is None else (core_where, shell_where)
        return [f"module surface: {present} exists, {missing} does not: pin a kn-shell and a kn-core of one module surface"]
    a, b = _surface_specifiers(shell), _surface_specifiers(core)
    keys = sorted(k for k in a.keys() | b.keys() if a.get(k) != b.get(k))
    named = ", ".join(keys) if keys else "no specifier (the bytes differ)"
    return [f"module surface: {shell_where} differs from {core_where}: {named}; vendor kn-protocol's ui/module-surface.json into both"]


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
    exported = {env_name(n) for n in data["services"]}
    for file, services in compose_services(root, phase).items():
        for svc, definition in services.items():
            for var in IMAGE_VAR.findall(str(definition.get("image", ""))):
                if var not in exported:
                    problems.append(f"{file}: services.{svc} reads {var}, which `env` does not export")
    return problems


# --- pin ------------------------------------------------------------------------------------


def parse_sets(items: list[str]) -> dict[str, str]:
    sets = {}
    for item in items:
        name, sep, value = item.partition("=")
        if not sep or not name or not value:
            raise SystemExit(f"distribution: --set {item!r} is not NAME=VALUE")
        sets[name] = value
    return sets


def latest_image_commit(sources: Sources, repo: str, repository: str) -> tuple[str, str, str]:
    """The newest first-parent commit of `main` with an image `<repository>:<commit>` (kn.yml
    builds one only for commits that change kn's paths)."""
    for commit in sources.history(repo, "main", KN_IMAGE_LOOKBACK):
        digest, how = sources.digest(repository, commit, repo)
        if digest:
            return commit, digest, how
        if how != NO_IMAGE:
            raise Problem(f"{repository}:{commit}: {how}")
    raise Problem(f"no {repository}:<commit> image among the last {KN_IMAGE_LOOKBACK} commits of {repo} main")


def default_services(root: Path, sources: Sources) -> dict[str, dict[str, Any]]:
    """A first pin's services: `kn` (kn/ of this repo); every kelta-io repo `kn/Cargo.toml` pins
    that published an image `ghcr.io/<owner>/<repo>:<commit>` at that tag (the others are
    libraries); every compose git build context (kn-shell)."""
    services: dict[str, dict[str, Any]] = {"kn": {"repo": SELF_REPO, "path": "kn", "image": f"ghcr.io/{OWNER}/kn"}}
    for dep in cargo_deps((root / "kn" / "Cargo.toml").read_text(), "kn/Cargo.toml"):
        key = dep.repo.split("/")[1]
        if key in services or dep.kind != "tag":
            continue
        commit = sources.peel(dep.repo, dep.ref)
        repository = f"ghcr.io/{OWNER}/{key}"
        if commit and sources.digest(repository, commit, dep.repo)[0]:
            services[key] = {"repo": dep.repo, "tag": dep.ref, "image": repository}
    for repo, ref in sorted(compose_build_refs(root).items()):
        key = repo.split("/")[1]
        services.setdefault(key, {"repo": repo, "tag": ref, "image": f"ghcr.io/{OWNER}/{key}"})
    return services


def _cli_manifest(service: dict[str, Any], found: dict[str, ImageFile]) -> tuple[dict[str, Any] | None, list[str]]:
    """kn-cli's served manifest, checked against the service's tag and commit (spec p5/19 C22, C28)."""
    entry = found.get("manifest.json")
    if entry is None or entry.text is None:
        return None, [f"services.{CLI_SERVICE}: the image serves no /cli/manifest.json"]
    try:
        manifest = json.loads(entry.text)
    except json.JSONDecodeError:
        return None, [f"services.{CLI_SERVICE}: /cli/manifest.json is not JSON"]
    problems = []
    tag = (service.get("tag") or "").removeprefix("v")
    if manifest.get("version") != tag or manifest.get("commit") != service.get("commit"):
        problems.append(
            f"services.{CLI_SERVICE}: the image's manifest names {manifest.get('version')} at {manifest.get('commit')}, "
            f"the file {service.get('tag')} at {service.get('commit')}"
        )
    targets = manifest.get("targets") if isinstance(manifest.get("targets"), dict) else {}
    if sorted(targets) != list(CLI_TARGETS):
        problems.append(f"services.{CLI_SERVICE}: the manifest's targets are {sorted(targets)}, not {list(CLI_TARGETS)}")
    return manifest, problems


def cli_pin_files(service: dict[str, Any], sources: Sources) -> dict[str, dict[str, Any]]:
    """`pin`: kn-cli's `files`, each target's SHA-256 and size as the image's manifest names them
    (spec p5/19 C23). `check` then proves the binaries match."""
    manifest, problems = _cli_manifest(service, sources.image_files(service["image"], CLI_ROOT))
    if problems or manifest is None:
        raise Problem("; ".join(problems))
    return {
        target: {"sha256": manifest["targets"][target]["sha256"], "size": manifest["targets"][target]["size"]}
        for target in CLI_TARGETS
    }


def cli_files_problems(data: dict[str, Any], sources: Sources) -> list[str]:
    """Spec p5/19 C23: kn-cli's image serves exactly the pinned files: its manifest and its
    SHA256SUMS name each target's pinned digest (and the manifest its size), and each binary's own
    digest and size are the pin's."""
    service = data["services"].get(CLI_SERVICE)
    if service is None:
        return []
    pinned = service.get("files")
    if not isinstance(pinned, dict) or sorted(pinned) != list(CLI_TARGETS):
        return [f"services.{CLI_SERVICE}: files pins {sorted(pinned or {})}, not {list(CLI_TARGETS)}: run pin"]
    found = sources.image_files(service["image"], CLI_ROOT)
    manifest, problems = _cli_manifest(service, found)
    if manifest is None:
        return problems
    sums_file = found.get("SHA256SUMS")
    sums: dict[str, str] = {}
    for line in (sums_file.text if sums_file and sums_file.text else "").splitlines():
        digest, _, name = line.partition("  ")
        sums[name] = digest
    for target in CLI_TARGETS:
        pin_entry = pinned[target]
        entry = manifest.get("targets", {}).get(target) or {}
        name = f"kelta-{target}"
        if (entry.get("sha256"), entry.get("size")) != (pin_entry["sha256"], pin_entry["size"]):
            problems.append(f"services.{CLI_SERVICE}: the manifest's {target} is {entry.get('sha256')} ({entry.get('size')} bytes), the pin {pin_entry['sha256']} ({pin_entry['size']})")
        if sums.get(name) != pin_entry["sha256"]:
            problems.append(f"services.{CLI_SERVICE}: SHA256SUMS names {name} {sums.get(name) or 'nowhere'}, the pin {pin_entry['sha256']}")
        path = str(entry.get("path") or "")
        binary = found.get(path.removeprefix("/cli/")) if path.startswith("/cli/releases/") else None
        if binary is None:
            problems.append(f"services.{CLI_SERVICE}: the image serves no file at {path or target}")
        elif (binary.sha256, binary.size) != (pin_entry["sha256"], pin_entry["size"]):
            problems.append(f"services.{CLI_SERVICE}: {path} is {binary.sha256} ({binary.size} bytes), the pin {pin_entry['sha256']} ({pin_entry['size']})")
    return problems


def phase_services(root: Path, phase: int, current: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    """`pin --phase`'s services (spec p3/16 C5): one per platform service the phase's stacks run,
    each the current file's entry when it has one, else `kn` from kn-dev's `kn/` or the kelta-io
    repo of that name at the tag `pin` finds for it."""
    known = (current or {}).get("services", {})
    services: dict[str, dict[str, Any]] = {}
    for key in platform_service_names(root, phase):
        if key in known:
            services[key] = dict(known[key])
        elif key == "kn":
            services[key] = {"repo": SELF_REPO, "path": "kn", "image": f"ghcr.io/{OWNER}/kn"}
        elif key in SDK_IMAGES:
            services[key] = {"repo": SDK_REPO, "tag": None, "image": f"ghcr.io/{OWNER}/{key}"}
        else:
            services[key] = {"repo": f"{OWNER}/{key}", "tag": None, "image": f"ghcr.io/{OWNER}/{key}"}
    return services


SERVICE_KEYS = ("repo", "tag", "commit", "path", "image", "files")


def pin(
    current: dict[str, Any] | None,
    sets: dict[str, str],
    sources: Sources,
    root: Path = ROOT,
    name: str | None = None,
    log=print,
    phase: int | None = None,
    node_sdk: dict[str, int] | None = None,
) -> dict[str, Any]:
    """The pinned file. Without `phase` it keeps the current file's phase and services; with it,
    the file is that phase's (`phase: n`, `name: phase-<n>` unless `name` is given) and its
    services and infrastructure are the ones the phase's stacks run (spec p3/16 C5). From phase 2
    `gate.nodeSdk` is `node_sdk`, else the current file's while kn-sdk-web's commit is unchanged."""
    if current and current.get("mode") == "source-candidate":
        raise Problem("pin is released-only; use candidate with explicit full source commits")
    if phase is not None and (type(phase) is not int or phase < 1):
        raise Problem("--phase must be a positive integer")
    selected = phase if phase is not None else distribution_phase(current or {})
    if phase is not None:
        services = phase_services(root, phase, current)
    elif current:
        services = {k: dict(v) for k, v in current["services"].items()}
    else:
        services = default_services(root, sources)
    unknown = set(sets) - set(services)
    if unknown:
        raise Problem(f"--set names no service: {', '.join(sorted(unknown))} (services: {', '.join(services)})")

    # Untagged services (kn): a commit with an image, --set or the newest on main.
    for key, service in services.items():
        if "tag" in service:
            continue
        repository = image_name(service["image"])
        if key in sets:
            commit = sets[key]
            if not SHA.match(commit):
                raise Problem(f"--set {key}={commit}: a full commit sha")
            digest, how = sources.digest(repository, commit, service["repo"])
            if not digest:
                raise Problem(f"{repository}:{commit}: {how}")
        else:
            commit, digest, how = latest_image_commit(sources, service["repo"], repository)
        log(f"distribution: {key} {commit[:12]}: {repository}@{digest} ({how})")
        service.update(commit=commit, image=f"{repository}@{digest}")

    # Tagged services: --set, else the tag an untagged service's build pins (kn/Cargo.toml),
    # else a compose git build context's default ref, else the current file's.
    built_with: dict[str, str] = {}
    for service in services.values():
        if "tag" not in service and service.get("path"):
            for dep in manifest_deps(sources, service["repo"], service["commit"], service["commit"][:12], service["path"]):
                if dep.kind == "tag":
                    built_with.setdefault(dep.repo, dep.ref)
    build_refs = compose_build_refs(root, selected)
    for key, service in services.items():
        if "tag" not in service:
            continue
        tag = sets.get(key) or built_with.get(service["repo"]) or build_refs.get(service["repo"]) or service["tag"]
        if not tag:
            raise Problem(f"services.{key}: no manifest or compose build context names a tag of {service['repo']}: --set {key}=<tag>")
        commit = sources.peel(service["repo"], tag)
        if commit is None:
            raise Problem(f"{service['repo']} has no tag {tag}")
        repository = image_name(service["image"])
        digest, how = sources.digest(repository, commit, service["repo"])
        if not digest:
            raise Problem(f"{repository}:{commit} ({service['repo']} {tag}): {how}")
        log(f"distribution: {key} {tag} = {commit[:12]}: {repository}@{digest} ({how})")
        service.update(tag=tag, commit=commit, image=f"{repository}@{digest}")
    if CLI_SERVICE in services:
        services[CLI_SERVICE]["files"] = cli_pin_files(services[CLI_SERVICE], sources)
        log(f"distribution: {CLI_SERVICE} files {', '.join(services[CLI_SERVICE]['files'])}")
    services = {k: {f: v[f] for f in SERVICE_KEYS if f in v} for k, v in services.items()}

    found = discover(services, sources)
    if found.problems:
        raise Problem("; ".join(found.problems))
    infra, infra_problems = compose_infrastructure(root, selected)
    if infra_problems:
        raise Problem("; ".join(infra_problems))

    gate = (current or {}).get("gate", {})
    versions = {v.lstrip("=") for v in acceptance_playwright(root).values()}
    if len(versions) != 1:
        raise Problem(f"acceptance/ installs {PLAYWRIGHT} {sorted(versions) or 'nowhere'}: one version expected")
    version = versions.pop()
    distro = re.search(r":v[^-@]+-(?P<d>[a-z]+)", gate.get("playwright", ""))
    tag = f"v{version}-{distro.group('d') if distro else 'noble'}"
    digest, how = sources.digest("mcr.microsoft.com/playwright", tag)
    if not digest:
        raise Problem(f"mcr.microsoft.com/playwright:{tag}: {how}")
    log(f"distribution: playwright {tag}")

    gate_pins: dict[str, Any] = {"playwright": f"mcr.microsoft.com/playwright:{tag}@{digest}"}
    if selected >= 2:
        sdk_commit = found.libraries.get("kn-sdk-web", {}).get("commit")
        kept = (current or {}).get("libraries", {}).get("kn-sdk-web", {}).get("commit") == sdk_commit
        node = node_sdk or (gate.get("nodeSdk") if kept else None)
        if node:
            gate_pins["nodeSdk"] = dict(node)
    return {
        "schema": 1,
        **({"phase": selected} if phase is not None or "phase" in (current or {}) else {}),
        "name": name or (f"phase-{phase}" if phase is not None else None) or (current or {}).get("name") or "phase-1",
        "services": services,
        "libraries": found.libraries,
        "infrastructure": dict(sorted(infra.items())),
        "gate": gate_pins,
    }


# --- main -----------------------------------------------------------------------------------


def get(data: Any, key: str) -> Any:
    if key == "phase" and isinstance(data, dict):
        return distribution_phase(data)
    for part in key.split("."):
        if not isinstance(data, dict) or part not in data:
            raise SystemExit(f"distribution: no {key}")
        data = data[part]
    return data


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("--file", type=Path, default=DEFAULT_FILE)
    sub = parser.add_subparsers(dest="command", required=True)
    p_pin = sub.add_parser("pin", help="write the file")
    p_pin.add_argument("--set", action="append", default=[], metavar="NAME=VALUE")
    p_pin.add_argument("--name")
    p_pin.add_argument("--phase", type=int, help="pin this phase's services and infrastructure (default: the file's phase)")
    p_pin.add_argument("--node-artifact", metavar="RUN_ID:ARTIFACT_ID",
                       help="from phase 2: kn-sdk-web's Node candidate artifact for the pinned kn-sdk-web commit")
    p_candidate = sub.add_parser("candidate", help="write a verified unreleased exact-source candidate")
    p_candidate.add_argument("--set", action="append", default=[], metavar="NAME=COMMIT")
    p_candidate.add_argument("--artifact", action="append", default=[], metavar="NAME=RUN_ID:ARTIFACT_ID")
    p_candidate.add_argument("--node-artifact", required=True, metavar="RUN_ID:ARTIFACT_ID")
    p_candidate.add_argument("--name", default="phase-2-candidate")
    sub.add_parser("check", help="check the file against the repos, the registries and the stacks")
    sub.add_parser("env", help="export one <NAME>_IMAGE per service")
    p_get = sub.add_parser("get", help="print one value by dotted key")
    p_get.add_argument("key")
    p_stack = sub.add_parser("stack-files", help="print the phase-bound gate compose files")
    p_stack.add_argument("topology", choices=("all-in-one", "split"))
    p_stack.add_argument("--phase", required=True, type=int)
    args = parser.parse_args(argv)

    if args.command == "candidate" and not args.file.resolve().is_relative_to(ROOT / "candidates"):
        parser.error("candidate writes require --file under this checkout's candidates/ directory")

    if args.command == "stack-files":
        try:
            if distribution_phase(load_file(args.file)) != args.phase:
                raise Problem("distribution phase differs from the selected gate phase")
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
            if args.command == "candidate":
                from candidate_distribution import construct, reference

                def unique(items):
                    values = parse_sets(items)
                    if len(values) != len(items):
                        raise Problem("candidate inputs may not repeat a service name")
                    return values

                data = construct(unique(args.set),
                                 {name: reference(value) for name, value in unique(args.artifact).items()},
                                 reference(args.node_artifact), sources, ROOT, args.name)
                args.file.parent.mkdir(parents=True, exist_ok=True)
                temporary = None
                try:
                    with tempfile.NamedTemporaryFile(mode="w", dir=args.file.parent, delete=False, prefix=".candidate-") as output:
                        temporary = Path(output.name)
                        output.write(dump(data))
                    temporary.replace(args.file)
                finally:
                    if temporary is not None:
                        temporary.unlink(missing_ok=True)
                say(f"distribution: wrote verified candidate {args.file.name}")
                return 0
            if args.command == "pin":
                current = load_file(args.file) if args.file.exists() else None
                node = None
                if args.node_artifact:
                    from candidate_distribution import reference

                    node = reference(args.node_artifact)
                data = pin(current, parse_sets(args.set), sources, name=args.name, log=say, phase=args.phase, node_sdk=node)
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
    say(f"distribution: {args.file.name} matches the repos, the registries and the stacks (sha256 {hashlib.sha256(args.file.read_bytes()).hexdigest()})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
