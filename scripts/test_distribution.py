"""Tests of scripts/distribution.py (spec p1/12, R17–R19): one fixture per `check` failure, the
pin rules (the latest kn commit with an image, peeled tags, discovered libraries) and `env`.

    python3 -m unittest discover -s scripts -p 'test_*.py'

No network: the repos, the tags and the registry are a fake (FakeSources).
"""

from __future__ import annotations

import contextlib
import copy
import io
import json
import sys
import tempfile
import textwrap
import unittest
from unittest import mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import distribution as d  # noqa: E402

C = {name: (str(i) * 40)[:40] for i, name in enumerate("abcdefghij")}
DIGEST = {name: "sha256:" + (str(i) * 64)[:64] for i, name in enumerate("abcdefghij")}
PW = "mcr.microsoft.com/playwright:v1.64.1-noble@sha256:" + "f" * 64


def cargo(*deps: tuple[str, str, str], patch: tuple[str, str] | None = None) -> str:
    lines = ["[package]", 'name = "x"', "", "[dependencies]"]
    for crate, repo, tag in deps:
        lines.append(f'{crate} = {{ git = "https://github.com/kelta-io/{repo}", tag = "{tag}" }}')
    if patch:
        lines += ["", "[patch.crates-io]", f'pingora-core = {{ git = "https://github.com/kelta-io/{patch[0]}", tag = "{patch[1]}" }}']
    return "\n".join(lines) + "\n"


def lock(*sources: tuple[str, str, str]) -> str:
    out = ["version = 4", ""]
    for i, (repo, tag, commit) in enumerate(sources):
        out += ["[[package]]", f'name = "p{i}"', 'version = "0.1.0"', f'source = "git+https://github.com/kelta-io/{repo}?tag={tag}#{commit}"', ""]
    return "\n".join(out)


CATALOG = json.dumps(
    {"collection": "components", "records": [{"key": "kn.button", "version": "1.0.0"}, {"key": "kn.card", "version": "1.0.0"}]},
    indent=2,
    sort_keys=True,
) + "\n"


MESSAGES = json.dumps({"shell.setup.description": "Configure this workspace.", "shell.setup.title": "Setup"}, indent=2, sort_keys=True) + "\n"
SURFACE = json.dumps({"formatVersion": 1, "specifiers": {"react": {"version": "1.0.0", "exports": ["useState"]}}}, indent=2) + "\n"


class FakeSources:
    """Repos as `{(repo, commit): {path: text}}`, tags as `{(repo, tag): commit}`, images as
    `{(name, ref): digest}`."""

    def __init__(self) -> None:
        self.trees: dict[tuple[str, str], dict[str, str]] = {}
        self.tags: dict[tuple[str, str], str] = {}
        self.images: dict[tuple[str, str], str] = {}
        self.main: dict[str, list[str]] = {}
        # Image filesystems by image reference: {path: ImageFile}, with the paths as in the image.
        self.image_trees: dict[str, dict[str, d.ImageFile]] = {}

    def peel(self, repo, tag):
        return self.tags.get((repo, tag))

    def tags_at(self, repo, commit):
        return sorted(t for (r, t), c in self.tags.items() if r == repo and c == commit)

    def branch(self, repo, branch):
        return (self.main.get(repo) or [None])[0]

    def files(self, repo, commit):
        return sorted(self.trees.get((repo, commit), {}))

    def read(self, repo, commit, path):
        return self.trees.get((repo, commit), {}).get(path)

    def history(self, repo, branch, limit):
        return self.main.get(repo, [])[:limit]

    def digest(self, name, ref, repo=None):
        found = self.images.get((name, ref))
        return (found, "registry") if found else (None, d.NO_IMAGE)

    def image_files(self, image, prefix):
        tree = self.image_trees.get(image, {})
        return {path.removeprefix(prefix): f for path, f in tree.items() if path.startswith(prefix)}


def world() -> tuple[FakeSources, dict]:
    """A consistent platform: kn (kn/ of kn-dev) links kn-core, kn-identity and kn-edge; kn-identity
    links kn-core; all build with kn-sdk-rust v1; kn-edge patches pingora; the shell uses kn-sdk-web."""
    s = FakeSources()
    s.tags.update(
        {
            ("kelta-io/kn-core", "v1.0.0"): C["a"],
            ("kelta-io/kn-identity", "v2.0.0"): C["b"],
            ("kelta-io/kn-edge", "v3.0.0"): C["c"],
            ("kelta-io/kn-shell", "v4.0.0"): C["d"],
            ("kelta-io/kn-sdk-rust", "v1"): C["e"],
            ("kelta-io/kn-sdk-web", "v1"): C["f"],
            ("kelta-io/pingora", "0.9.0-kn.3"): C["g"],
        }
    )
    sdk = ("kn-db", "kn-sdk-rust", "v1")
    pingora = ("pingora", "0.9.0-kn.3")
    s.trees[("kelta-io/kn-dev", C["h"])] = {
        "kn/Cargo.toml": cargo(sdk, ("kn-core", "kn-core", "v1.0.0"), ("kn-identity", "kn-identity", "v2.0.0"), ("kn-edge", "kn-edge", "v3.0.0"), patch=pingora),
        "kn/Cargo.lock": lock(("kn-sdk-rust", "v1", C["e"]), ("kn-core", "v1.0.0", C["a"]), ("pingora", "0.9.0-kn.3", C["g"])),
        "spikes/x/Cargo.toml": cargo(("old", "kn-sdk-rust", "v0")),
    }
    s.trees[("kelta-io/kn-core", C["a"])] = {"Cargo.toml": cargo(sdk), "crates/a/Cargo.toml": cargo()}
    s.trees[("kelta-io/kn-identity", C["b"])] = {"Cargo.toml": cargo(sdk, ("kn-core", "kn-core", "v1.0.0"))}
    s.trees[("kelta-io/kn-edge", C["c"])] = {"Cargo.toml": cargo(sdk, patch=pingora)}
    s.trees[("kelta-io/kn-shell", C["d"])] = {
        "package.json": '{"dependencies": {"@kn/sdk": "git+ssh://git@github.com/kelta-io/kn-sdk-web.git#v1&path:/packages/sdk"}}'
    }
    s.trees[("kelta-io/kn-sdk-rust", C["e"])] = {"Cargo.toml": cargo()}
    s.trees[("kelta-io/kn-sdk-web", C["f"])] = {"package.json": "{}"}
    s.trees[("kelta-io/pingora", C["g"])] = {"Cargo.toml": cargo()}
    images = {
        "kn": (C["h"], DIGEST["h"]),
        "kn-core": (C["a"], DIGEST["a"]),
        "kn-identity": (C["b"], DIGEST["b"]),
        "kn-edge": (C["c"], DIGEST["c"]),
        "kn-shell": (C["d"], DIGEST["d"]),
    }
    for name, (commit, digest) in images.items():
        s.images[(f"ghcr.io/kelta-io/{name}", commit)] = digest
    s.images[("mcr.microsoft.com/playwright", "v1.64.1-noble")] = PW.split("@")[1]
    data = {
        "schema": 1,
        "name": "phase-1",
        "services": {
            "kn": {"repo": "kelta-io/kn-dev", "commit": C["h"], "path": "kn", "image": f"ghcr.io/kelta-io/kn@{DIGEST['h']}"},
            "kn-core": {"repo": "kelta-io/kn-core", "tag": "v1.0.0", "commit": C["a"], "image": f"ghcr.io/kelta-io/kn-core@{DIGEST['a']}"},
            "kn-identity": {"repo": "kelta-io/kn-identity", "tag": "v2.0.0", "commit": C["b"], "image": f"ghcr.io/kelta-io/kn-identity@{DIGEST['b']}"},
            "kn-edge": {"repo": "kelta-io/kn-edge", "tag": "v3.0.0", "commit": C["c"], "image": f"ghcr.io/kelta-io/kn-edge@{DIGEST['c']}"},
            "kn-shell": {"repo": "kelta-io/kn-shell", "tag": "v4.0.0", "commit": C["d"], "image": f"ghcr.io/kelta-io/kn-shell@{DIGEST['d']}"},
        },
        "libraries": {
            "kn-sdk-rust": {"repo": "kelta-io/kn-sdk-rust", "tag": "v1", "commit": C["e"]},
            "kn-sdk-web": {"repo": "kelta-io/kn-sdk-web", "tag": "v1", "commit": C["f"]},
            "pingora": {"repo": "kelta-io/pingora", "tag": "0.9.0-kn.3", "commit": C["g"]},
        },
        "infrastructure": {"nats": "nats:2@sha256:" + "1" * 64, "postgres": "postgres:15@sha256:" + "2" * 64},
        "gate": {"playwright": PW},
    }
    return s, data


COMPOSE = """\
include: [compose/infra.yaml]
services:
  kn:
    image: ${KN_IMAGE:?run distribution.py env}
  kn-shell:
    image: kelta-next/kn-shell:dev
    build:
      context: https://github.com/kelta-io/kn-shell.git#${KN_DEV_SHELL_REF:-v4.0.0}
"""
INFRA = f"""\
services:
  postgres:
    image: postgres:15@sha256:{"2" * 64}
    ports: !reset []
  nats:
    image: nats:2@sha256:{"1" * 64}
"""


# The later phases' stacks (spec p3/16 C5): the split stack's image variables, Phase 2's clock
# provider, Mailpit and kn-notify, Phase 3's GitHub stand-in in its test and gate overlays.
CLOCK = f"ghcr.io/kelta-io/kn-postgres-clock:{C['j']}@sha256:" + "3" * 64
MAILPIT = "axllent/mailpit:v1@sha256:" + "4" * 64
STAND_IN = f"ghcr.io/kelta-io/kn-github-stand-in:{C['j']}@sha256:" + "5" * 64
PHASE_FILES = {
    "compose.split.yaml": textwrap.dedent(
        """\
        include: [compose/infra.yaml]
        services:
          kn-core:
            image: ${KN_CORE_IMAGE:?run distribution.py env}
          kn-identity:
            image: ${KN_IDENTITY_IMAGE:?run distribution.py env}
          kn-edge:
            image: ${KN_EDGE_IMAGE:?run distribution.py env}
          kn-shell:
            image: ${KN_SHELL_IMAGE:?run distribution.py env}
        """
    ),
    "compose.p2.yaml": textwrap.dedent(
        f"""\
        x-kn-phase: 2
        services:
          postgres:
            image: {CLOCK}
          mailpit:
            image: {MAILPIT}
          kn-rate-admission:
            image: ${{KN_IMAGE:-kelta-next/kn:dev}}
        """
    ),
    "compose.split.p2.yaml": "x-kn-phase: 2\nservices:\n  kn-notify:\n    image: ${KN_NOTIFY_IMAGE:?run distribution.py env}\n",
    "compose/github-stand-in.yaml": f"x-kn-phase: 3\nservices:\n  github-stand-in:\n    image: {STAND_IN}\n",
    "compose.p3.test.yaml": "x-kn-phase: 3\ninclude: [compose/github-stand-in.yaml]\nservices:\n  kn:\n    environment: {KN_TLS_EXTRA_CA_FILE: /ca.pem}\n",
    "compose.p3.gate.yaml": "x-kn-phase: 3\nservices:\n  github-stand-in:\n    ports: !reset []\n",
}


ACCEPTANCE = {
    "api/package.json": '{"devDependencies": {"@playwright/test": "1.64.1"}}',
    "ui/package.json": '{"devDependencies": {"@playwright/test": "^1.64.1"}}',
    "ui/package-lock.json": '{"packages": {"node_modules/@playwright/test": {"version": "1.64.1"}}}',
    "gate/package.json": '{"devDependencies": {}}',
}


class Repo:
    """A kn-dev root in a temporary folder: compose files and the acceptance/ suites' manifests."""

    def __init__(self, compose: str = COMPOSE, infra: str = INFRA) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        (self.root / "compose").mkdir()
        (self.root / "compose.yaml").write_text(compose)
        (self.root / "compose" / "infra.yaml").write_text(infra)
        for path, text in ACCEPTANCE.items():
            (self.root / "acceptance" / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / "acceptance" / path).write_text(text)

    def add(self, files: dict[str, str]) -> None:
        for path, text in files.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(text)

    def close(self) -> None:
        self._tmp.cleanup()


class CheckTest(unittest.TestCase):
    def setUp(self) -> None:
        self.sources, self.data = world()
        self.repo = Repo()
        self.addCleanup(self.repo.close)

    def problems(self) -> list[str]:
        return d.check(self.data, self.sources, self.repo.root, log=lambda _: None)

    def assertProblem(self, fragment: str) -> None:
        found = self.problems()
        self.assertTrue(any(fragment in p for p in found), f"no problem with {fragment!r} in {found}")

    def test_a_consistent_file_passes(self) -> None:
        self.assertEqual(self.problems(), [])

    def test_the_schema_refuses_a_digestless_image(self) -> None:
        self.data["services"]["kn-core"]["image"] = "ghcr.io/kelta-io/kn-core:1.0.0"
        self.assertProblem("schema: services.kn-core.image")

    def test_the_schema_refuses_an_unknown_key(self) -> None:
        self.data["gate"]["extra"] = 1
        self.assertProblem("schema: gate")

    def test_a_tag_that_peels_to_another_commit_fails(self) -> None:
        self.sources.tags[("kelta-io/kn-edge", "v3.0.0")] = C["j"]
        self.assertProblem(f"services.kn-edge: kelta-io/kn-edge v3.0.0 is {C['j']}")

    def test_a_library_tag_that_moved_fails(self) -> None:
        self.data["libraries"]["kn-sdk-web"]["commit"] = C["j"]
        self.assertProblem("libraries.kn-sdk-web")

    def test_an_image_whose_commit_tag_has_another_digest_fails(self) -> None:
        self.sources.images[("ghcr.io/kelta-io/kn-identity", C["b"])] = DIGEST["j"]
        self.assertProblem(f"services.kn-identity: ghcr.io/kelta-io/kn-identity:{C['b']} is {DIGEST['j']}")

    def test_a_missing_image_fails(self) -> None:
        del self.sources.images[("ghcr.io/kelta-io/kn", C["h"])]
        self.assertProblem("is unresolved")

    def test_kn_cargo_toml_naming_another_tag_fails(self) -> None:
        tree = self.sources.trees[("kelta-io/kn-dev", C["h"])]
        tree["kn/Cargo.toml"] = tree["kn/Cargo.toml"].replace('"kn-edge", tag = "v3.0.0"', '"kn-edge", tag = "v3.0.1"').replace(
            'kn-edge", tag = "v3.0.0"', 'kn-edge", tag = "v3.0.1"'
        )
        self.sources.tags[("kelta-io/kn-edge", "v3.0.1")] = C["j"]
        self.assertProblem("names kelta-io/kn-edge tag v3.0.1, the file v3.0.0")

    def test_kn_cargo_lock_locking_another_commit_fails(self) -> None:
        tree = self.sources.trees[("kelta-io/kn-dev", C["h"])]
        tree["kn/Cargo.lock"] = lock(("kn-core", "v1.0.0", C["j"]))
        self.assertProblem(f"kn/Cargo.lock locks kelta-io/kn-core tag v1.0.0 at {C['j']}")

    def test_two_services_on_two_tags_of_one_library_fail(self) -> None:
        self.sources.tags[("kelta-io/kn-sdk-rust", "v2")] = C["j"]
        self.sources.trees[("kelta-io/kn-sdk-rust", C["j"])] = {"Cargo.toml": cargo()}
        self.sources.trees[("kelta-io/kn-edge", C["c"])]["Cargo.toml"] = cargo(("kn-db", "kn-sdk-rust", "v2"), patch=("pingora", "0.9.0-kn.3"))
        self.assertProblem("kelta-io/kn-sdk-rust is pinned at 2 tags: v1 by ")

    def test_a_service_linking_another_tag_of_a_service_fails(self) -> None:
        # P3 finding (c): the kn-core kn-identity links is the kn-core service.
        self.sources.tags[("kelta-io/kn-core", "v0.9.0")] = C["j"]
        self.sources.trees[("kelta-io/kn-core", C["j"])] = {"Cargo.toml": cargo()}
        self.sources.trees[("kelta-io/kn-identity", C["b"])]["Cargo.toml"] = cargo(("kn-db", "kn-sdk-rust", "v1"), ("kn-core", "kn-core", "v0.9.0"))
        self.assertProblem("names kelta-io/kn-core v0.9.0, but the service kn-core is v1.0.0")

    def shell_names_sdk_by(self, ref: str) -> None:
        self.sources.trees[("kelta-io/kn-shell", C["d"])]["package.json"] = (
            '{"dependencies": {"@kn/sdk": "git+ssh://git@github.com/kelta-io/kn-sdk-web.git#' + ref + '&path:/packages/sdk"}}'
        )

    def test_a_commit_one_tag_names_is_that_tag(self) -> None:
        self.shell_names_sdk_by(C["f"])
        self.assertEqual(self.problems(), [])
        found = d.discover(self.data["services"], self.sources)
        self.assertEqual(found.libraries["kn-sdk-web"], {"repo": "kelta-io/kn-sdk-web", "tag": "v1", "commit": C["f"]})

    def test_a_commit_no_tag_names_fails(self) -> None:
        self.shell_names_sdk_by(C["j"])
        self.assertProblem(f"names kelta-io/kn-sdk-web by rev {C['j']!r}, which no tag names")

    def test_a_commit_two_tags_name_fails(self) -> None:
        self.sources.tags[("kelta-io/kn-sdk-web", "v1-again")] = C["f"]
        self.shell_names_sdk_by(C["f"])
        self.assertProblem(f"names kelta-io/kn-sdk-web by rev {C['f']!r}, which 2 tags name: v1, v1-again")

    def test_a_short_commit_fails(self) -> None:
        # Only a full commit can be matched to a tag; a short one reads as a tag name.
        self.shell_names_sdk_by(C["f"][:12])
        self.assertProblem(f"names kelta-io/kn-sdk-web {C['f'][:12]}, which is not a tag of it")

    def test_ls_remote_tags_peel_annotated_tags(self) -> None:
        text = f"{C['a']}\trefs/tags/v1\n{C['b']}\trefs/tags/v2\n{C['c']}\trefs/tags/v2^{{}}\n{C['d']}\trefs/heads/main\n"
        self.assertEqual(d.parse_tags(text), {"v1": C["a"], "v2": C["c"]})

    def test_a_dependency_by_branch_fails(self) -> None:
        self.sources.trees[("kelta-io/kn-shell", C["d"])]["package.json"] = (
            '{"dependencies": {"@kn/sdk": "git+ssh://git@github.com/kelta-io/kn-sdk-web.git&path:/packages/sdk"}}'
        )
        self.assertProblem("names kelta-io/kn-sdk-web by none")

    def test_a_library_the_services_no_longer_use_fails(self) -> None:
        self.data["libraries"]["kn-protocol"] = {"repo": "kelta-io/kn-protocol", "tag": "v1", "commit": C["j"]}
        self.sources.tags[("kelta-io/kn-protocol", "v1")] = C["j"]
        self.assertProblem("run pin")

    def catalogs(self, shell: str | None, core: str | None) -> None:
        for (repo, commit), text in ((("kelta-io/kn-shell", C["d"]), shell), (("kelta-io/kn-core", C["a"]), core)):
            tree = self.sources.trees[(repo, commit)]
            path = "catalog/components.json" if repo.endswith("kn-shell") else "metadata/system/records/components.json"
            if text is None:
                tree.pop(path, None)
            else:
                tree[path] = text

    def test_one_catalog_in_shell_and_core_passes(self) -> None:
        self.catalogs(CATALOG, CATALOG)
        self.assertEqual(self.problems(), [])

    def test_catalog_skew_fails_naming_the_keys(self) -> None:
        self.catalogs(CATALOG, CATALOG.replace('"version": "1.0.0"', '"version": "1.1.0"', 1))
        self.assertProblem("kn-shell v4.0.0 catalog/components.json differs from kn-core v1.0.0 metadata/system/records/components.json: kn.button;")

    def test_catalog_byte_skew_fails(self) -> None:
        self.catalogs(CATALOG, CATALOG.rstrip("\n"))
        self.assertProblem("no key (the bytes differ)")

    def test_a_catalog_on_one_side_only_fails(self) -> None:
        self.catalogs(CATALOG, None)
        self.assertProblem("kn-core v1.0.0 metadata/system/records/components.json does not")

    def messages(self, shell: str | None, core: str | None) -> None:
        for (repo, commit), text in ((("kelta-io/kn-shell", C["d"]), shell), (("kelta-io/kn-core", C["a"]), core)):
            tree = self.sources.trees[(repo, commit)]
            path = "mfe/setup/messages/en.json" if repo.endswith("kn-shell") else "metadata/ui-messages.en.json"
            if text is None:
                tree.pop(path, None)
            else:
                tree[path] = text

    def test_one_setup_copy_in_shell_and_core_passes(self) -> None:
        self.messages(MESSAGES, MESSAGES)
        self.assertEqual(self.problems(), [])

    def test_setup_copy_skew_fails_naming_the_keys(self) -> None:
        self.messages(MESSAGES, MESSAGES.replace('"Setup"', '"Admin"'))
        self.assertProblem("kn-shell v4.0.0 mfe/setup/messages/en.json differs from kn-core v1.0.0 metadata/ui-messages.en.json: shell.setup.title;")

    def test_setup_copy_byte_skew_fails(self) -> None:
        self.messages(MESSAGES, MESSAGES.rstrip("\n"))
        self.assertProblem("no key (the bytes differ)")

    def test_a_setup_copy_on_one_side_only_fails(self) -> None:
        self.messages(None, MESSAGES)
        self.assertProblem("kn-shell v4.0.0 mfe/setup/messages/en.json does not")

    def surfaces(self, shell: str | None, core: str | None) -> None:
        for (repo, commit), text in ((("kelta-io/kn-shell", C["d"]), shell), (("kelta-io/kn-core", C["a"]), core)):
            tree = self.sources.trees[(repo, commit)]
            path = "catalog/module-surface.json" if repo.endswith("kn-shell") else "schemas/ui/module-surface.json"
            if text is None:
                tree.pop(path, None)
            else:
                tree[path] = text

    def test_one_module_surface_in_shell_and_core_passes(self) -> None:
        self.surfaces(SURFACE, SURFACE)
        self.assertEqual(self.problems(), [])

    def test_module_surface_skew_fails_check(self) -> None:
        self.surfaces(SURFACE, SURFACE.replace('"1.0.0"', '"1.1.0"', 1))
        self.assertProblem("kn-shell v4.0.0 catalog/module-surface.json differs from kn-core v1.0.0 schemas/ui/module-surface.json: react;")

    def test_module_surface_byte_skew_fails(self) -> None:
        self.surfaces(SURFACE, SURFACE.rstrip("\n"))
        self.assertProblem("no specifier (the bytes differ)")

    def test_a_module_surface_on_one_side_only_fails(self) -> None:
        self.surfaces(None, SURFACE)
        self.assertProblem("kn-shell v4.0.0 catalog/module-surface.json does not")

    def test_infrastructure_drift_fails(self) -> None:
        self.data["infrastructure"]["postgres"] = "postgres:16@sha256:" + "3" * 64
        self.assertProblem("infrastructure.postgres: the compose files run postgres:15@")

    def test_infrastructure_no_stack_runs_fails(self) -> None:
        self.data["infrastructure"]["redis"] = "redis:7@sha256:" + "4" * 64
        self.assertProblem("infrastructure.redis: no compose file runs it")

    def test_an_image_variable_env_does_not_export_fails(self) -> None:
        self.repo.close()
        self.repo = Repo(compose=COMPOSE.replace("KN_IMAGE", "KN_CORE_IMAGES"))
        self.assertProblem("reads KN_CORE_IMAGES, which `env` does not export")

    def test_playwright_drift_fails(self) -> None:
        (self.repo.root / "acceptance/ui/package-lock.json").write_text(
            '{"packages": {"node_modules/@playwright/test": {"version": "1.65.0"}}}'
        )
        self.assertProblem("acceptance/ui/package.json installs @playwright/test 1.65.0")

    def test_the_gate_pins_no_suites_commit(self) -> None:
        self.data["gate"]["kn-acceptance"] = {"repo": "kelta-io/kn-acceptance", "commit": C["i"]}
        self.assertProblem("gate")


class PinTest(unittest.TestCase):
    def setUp(self) -> None:
        self.sources, self.data = world()
        self.repo = Repo()
        self.addCleanup(self.repo.close)

    def pin(self, current=None, **sets):
        return d.pin(current, sets, self.sources, self.repo.root, log=lambda _: None)

    def test_a_repin_of_a_consistent_platform_is_the_same_file(self) -> None:
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        self.assertEqual(self.pin(copy.deepcopy(self.data)), self.data)

    def test_kn_is_the_newest_main_commit_with_an_image(self) -> None:
        # P3 finding (a): kn.yml builds kn:<commit> only for commits that change kn's paths.
        self.sources.main["kelta-io/kn-dev"] = [C["j"], C["h"], C["g"]]
        pinned = self.pin(copy.deepcopy(self.data))
        self.assertEqual(pinned["services"]["kn"]["commit"], C["h"])

    def test_tags_follow_kn_cargo_toml(self) -> None:
        self.sources.main["kelta-io/kn-dev"] = [C["j"]]
        tree = dict(self.sources.trees[("kelta-io/kn-dev", C["h"])])
        tree["kn/Cargo.toml"] = tree["kn/Cargo.toml"].replace('kn-edge", tag = "v3.0.0"', 'kn-edge", tag = "v3.1.0"')
        self.sources.trees[("kelta-io/kn-dev", C["j"])] = tree
        self.sources.images[("ghcr.io/kelta-io/kn", C["j"])] = DIGEST["j"]
        self.sources.tags[("kelta-io/kn-edge", "v3.1.0")] = C["i"]
        self.sources.trees[("kelta-io/kn-edge", C["i"])] = self.sources.trees[("kelta-io/kn-edge", C["c"])]
        self.sources.images[("ghcr.io/kelta-io/kn-edge", C["i"])] = DIGEST["i"]
        pinned = self.pin(copy.deepcopy(self.data))
        self.assertEqual(pinned["services"]["kn-edge"], {
            "repo": "kelta-io/kn-edge", "tag": "v3.1.0", "commit": C["i"], "image": f"ghcr.io/kelta-io/kn-edge@{DIGEST['i']}",
        })

    def test_the_shell_tag_follows_the_compose_build_context(self) -> None:
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        current = copy.deepcopy(self.data)
        current["services"]["kn-shell"]["tag"] = "v3.9.9"
        self.assertEqual(self.pin(current)["services"]["kn-shell"]["tag"], "v4.0.0")

    def test_two_library_tags_refuse_a_pin(self) -> None:
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        self.sources.tags[("kelta-io/kn-sdk-rust", "v2")] = C["j"]
        self.sources.trees[("kelta-io/kn-sdk-rust", C["j"])] = {"Cargo.toml": cargo()}
        self.sources.trees[("kelta-io/kn-core", C["a"])]["Cargo.toml"] = cargo(("kn-db", "kn-sdk-rust", "v2"))
        with self.assertRaisesRegex(d.Problem, "pinned at 2 tags"):
            self.pin(copy.deepcopy(self.data))

    def test_a_set_names_no_service(self) -> None:
        with self.assertRaisesRegex(d.Problem, "--set names no service: kn-nope"):
            self.pin(copy.deepcopy(self.data), **{"kn-nope": "v1"})

    def test_the_gate_takes_the_playwright_of_acceptance(self) -> None:
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        self.assertEqual(self.pin(copy.deepcopy(self.data))["gate"], self.data["gate"])

    def test_dump_round_trips(self) -> None:
        text = d.dump(self.data)
        self.assertTrue(text.startswith("# kn-dev/distribution.yaml"))
        self.assertEqual(d.yaml.safe_load(text), self.data)

    def notify(self) -> None:
        """kn builds with kn-notify v5.0.0, which published an image."""
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        self.sources.trees[("kelta-io/kn-dev", C["h"])]["kn/Cargo.toml"] = cargo(
            ("kn-db", "kn-sdk-rust", "v1"),
            ("kn-core", "kn-core", "v1.0.0"),
            ("kn-identity", "kn-identity", "v2.0.0"),
            ("kn-edge", "kn-edge", "v3.0.0"),
            ("kn-notify", "kn-notify", "v5.0.0"),
            patch=("pingora", "0.9.0-kn.3"),
        )
        self.sources.tags[("kelta-io/kn-notify", "v5.0.0")] = C["i"]
        self.sources.trees[("kelta-io/kn-notify", C["i"])] = {"Cargo.toml": cargo(("kn-db", "kn-sdk-rust", "v1"))}
        self.sources.images[("ghcr.io/kelta-io/kn-notify", C["i"])] = DIGEST["i"]

    def test_pin_phase_3_takes_phase_3s_services_and_infrastructure(self) -> None:
        # Spec p3/16 C5: kn-notify, the clock provider as postgres, Mailpit and the stand-in.
        self.repo.add(PHASE_FILES)
        self.notify()
        pinned = d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None, phase=3,
                       node_sdk={"runId": 7, "artifactId": 70})
        self.assertEqual((pinned["phase"], pinned["name"]), (3, "phase-3"))
        self.assertEqual(pinned["gate"]["nodeSdk"], {"runId": 7, "artifactId": 70})
        self.assertEqual(list(pinned["services"]), ["kn", "kn-core", "kn-edge", "kn-identity", "kn-notify", "kn-shell"])
        self.assertEqual(pinned["services"]["kn-notify"], {
            "repo": "kelta-io/kn-notify", "tag": "v5.0.0", "commit": C["i"], "image": f"ghcr.io/kelta-io/kn-notify@{DIGEST['i']}",
        })
        for key in ("kn", "kn-core", "kn-edge", "kn-identity", "kn-shell"):
            self.assertEqual(pinned["services"][key], self.data["services"][key], key)
        self.assertEqual(pinned["infrastructure"], {
            "github-stand-in": STAND_IN, "mailpit": MAILPIT, "nats": "nats:2@sha256:" + "1" * 64, "postgres": CLOCK,
        })
        self.assertTrue(all("@sha256:" in image for image in pinned["infrastructure"].values()))
        # The file keeps its phase through the dump, `get phase` reports it, and `check` validates
        # it as any released file.
        written = d.yaml.safe_load(d.dump(pinned))
        self.assertEqual(written, pinned)
        self.assertEqual(d.get(written, "phase"), 3)
        self.assertEqual(d.check(written, self.sources, self.repo.root, log=lambda _: None), [])
        # A phase 3 file without the stand-in fails check.
        del written["infrastructure"]["github-stand-in"]
        self.assertIn(f"infrastructure.github-stand-in: the compose files run {STAND_IN}, the file pins nothing",
                      d.check(written, self.sources, self.repo.root, log=lambda _: None))

    def modules(self) -> None:
        """Phase 4 (spec p4/15 C4, C5): kn-billing v6.0.0 with an image, built on kn-sdk-rust v1, and
        kn-sdk-rust's two images at v1's commit."""
        self.repo.add({
            **PHASE_FILES,
            "compose/modules.yaml": textwrap.dedent(
                f"""\
                x-kn-phase: 4
                services:
                  stripe-mock:
                    image: stripe/stripe-mock@sha256:{"6" * 64}
                  kn-billing:
                    image: kelta-next/kn-billing:dev
                    build:
                      context: https://github.com/kelta-io/kn-billing.git#${{KN_DEV_BILLING_REF:-v6.0.0}}
                  kn-module-stub:
                    image: kelta-next/kn-module-stub:dev
                    build:
                      context: https://github.com/kelta-io/kn-sdk-rust.git#${{KN_DEV_SDK_REF:-v1}}
                """
            ),
            "compose.p4.test.yaml": "x-kn-phase: 4\ninclude: [compose/modules.yaml]\nservices: {}\n",
            "compose.p4.gate.yaml": textwrap.dedent(
                """\
                x-kn-phase: 4
                services:
                  kn-billing:
                    image: ${KN_BILLING_IMAGE:?run distribution.py env}
                  kn-module-stub:
                    image: ${KN_MODULE_STUB_IMAGE:?run distribution.py env}
                  kn-conformance:
                    image: ${KN_CONFORMANCE_IMAGE:?run distribution.py env}
                """
            ),
        })
        self.notify()
        self.sources.tags[("kelta-io/kn-billing", "v6.0.0")] = C["j"]
        self.sources.trees[("kelta-io/kn-billing", C["j"])] = {"Cargo.toml": cargo(("kn-module", "kn-sdk-rust", "v1"))}
        self.sources.images[("ghcr.io/kelta-io/kn-billing", C["j"])] = DIGEST["j"]
        self.sources.images[("ghcr.io/kelta-io/kn-module-stub", C["e"])] = DIGEST["e"]
        self.sources.images[("ghcr.io/kelta-io/kn-conformance", C["e"])] = DIGEST["f"]

    def test_pin_phase_4_takes_kn_billing_and_the_sdk_images(self) -> None:
        # Spec p4/15 C5: kn-billing by its compose build context's tag; the stub and the kit as
        # kn-sdk-rust's images at the SDK tag kn builds with; stripe-mock as infrastructure.
        self.modules()
        pinned = d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None, phase=4,
                       node_sdk={"runId": 7, "artifactId": 70})
        self.assertEqual(list(pinned["services"]), [
            "kn", "kn-billing", "kn-conformance", "kn-core", "kn-edge", "kn-identity", "kn-module-stub", "kn-notify", "kn-shell"])
        self.assertEqual(pinned["services"]["kn-billing"], {
            "repo": "kelta-io/kn-billing", "tag": "v6.0.0", "commit": C["j"], "image": f"ghcr.io/kelta-io/kn-billing@{DIGEST['j']}"})
        self.assertEqual(pinned["services"]["kn-module-stub"], {
            "repo": "kelta-io/kn-sdk-rust", "tag": "v1", "commit": C["e"], "image": f"ghcr.io/kelta-io/kn-module-stub@{DIGEST['e']}"})
        self.assertEqual(pinned["services"]["kn-conformance"], {
            "repo": "kelta-io/kn-sdk-rust", "tag": "v1", "commit": C["e"], "image": f"ghcr.io/kelta-io/kn-conformance@{DIGEST['f']}"})
        # kn-sdk-rust stays a library: the images are its, not a service other services link.
        self.assertEqual(pinned["libraries"]["kn-sdk-rust"], self.data["libraries"]["kn-sdk-rust"])
        self.assertEqual(pinned["infrastructure"]["stripe-mock"], "stripe/stripe-mock@sha256:" + "6" * 64)
        written = d.yaml.safe_load(d.dump(pinned))
        self.assertEqual(d.check(written, self.sources, self.repo.root, log=lambda _: None), [])
        self.assertIn("export KN_MODULE_STUB_IMAGE=ghcr.io/kelta-io/kn-module-stub@" + DIGEST["e"], d.env_lines(written))

    def test_the_stub_and_the_kit_match_the_pinned_kn_sdk_rust_tag(self) -> None:
        # Spec p4/15 C5: a stub or kit of another kn-sdk-rust tag than the services build with fails.
        self.modules()
        pinned = d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None, phase=4,
                       node_sdk={"runId": 7, "artifactId": 70})
        self.sources.tags[("kelta-io/kn-sdk-rust", "v0")] = C["i"]
        self.sources.images[("ghcr.io/kelta-io/kn-conformance", C["i"])] = DIGEST["i"]
        older = copy.deepcopy(pinned)
        older["services"]["kn-conformance"].update(tag="v0", commit=C["i"], image=f"ghcr.io/kelta-io/kn-conformance@{DIGEST['i']}")
        self.assertIn("services.kn-conformance: kelta-io/kn-sdk-rust v0, but the services build with v1: "
                      "the kit must test the SDK the modules are built on",
                      d.check(older, self.sources, self.repo.root, log=lambda _: None))
        other = copy.deepcopy(pinned)
        other["services"]["kn-module-stub"]["repo"] = "kelta-io/kn-module-stub"
        self.assertTrue(any(p.startswith("services.kn-module-stub: an image of kelta-io/kn-sdk-rust")
                            for p in d.check(other, self.sources, self.repo.root, log=lambda _: None)))

    def test_the_probes_kn_notify_manifest_carries_the_pinned_version(self) -> None:
        # Spec p4/15 C6: the conformance probe's copy of kn-notify's manifest is the pinned tag's.
        data = {"phase": 4, "services": {"kn-notify": {"tag": "v2.0.2"}}}
        path = self.repo.root / d.NOTIFY_MANIFEST
        self.assertEqual(d.notify_manifest_problems(data, self.repo.root), [], "no copy, nothing to check")
        path.parent.mkdir(parents=True)
        path.write_text(json.dumps({"id": "kn-notify", "version": "2.0.2"}))
        self.assertEqual(d.notify_manifest_problems(data, self.repo.root), [])
        path.write_text(json.dumps({"id": "kn-notify", "version": "2.0.1"}))
        self.assertEqual(d.notify_manifest_problems(data, self.repo.root), [
            f"{d.NOTIFY_MANIFEST}: version 2.0.1, but kn-notify is pinned at v2.0.2: copy "
            "crates/kn-notify/module/kn-module.json and kn-package.json from that tag"])
        self.assertEqual(d.notify_manifest_problems({**data, "phase": 3}, self.repo.root), [], "phase 4 only")

    def test_a_released_file_from_phase_2_names_its_node_sdk_artifact(self) -> None:
        # Spec p3/16 C5: the installed-package probe's archive is kn-sdk-web's Node candidate
        # artifact for the pinned kn-sdk-web commit; pin writes it, check requires it.
        self.repo.add(PHASE_FILES)
        self.notify()
        node = {"runId": 7, "artifactId": 70}
        pinned = d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None, phase=3, node_sdk=node)
        missing = copy.deepcopy(pinned)
        del missing["gate"]["nodeSdk"]
        self.assertIn("gate.nodeSdk: a phase 3 distribution names kn-sdk-web's Node candidate artifact for the "
                      "installed-package probe: pin --node-artifact RUN_ID:ARTIFACT_ID",
                      d.check(missing, self.sources, self.repo.root, log=lambda _: None))
        # A re-pin keeps it while kn-sdk-web's commit is unchanged, and drops it when that changes.
        self.assertEqual(d.pin(copy.deepcopy(pinned), {}, self.sources, self.repo.root, log=lambda _: None)["gate"]["nodeSdk"], node)
        moved = copy.deepcopy(pinned)
        moved["libraries"]["kn-sdk-web"]["commit"] = C["j"]
        self.assertNotIn("nodeSdk", d.pin(moved, {}, self.sources, self.repo.root, log=lambda _: None)["gate"])
        # A Phase 1 file never takes one.
        self.assertNotIn("nodeSdk", d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None,
                                          node_sdk=node)["gate"])

    def test_pin_phase_needs_a_tag_for_a_new_service(self) -> None:
        self.repo.add(PHASE_FILES)
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        with self.assertRaisesRegex(d.Problem, r"services\.kn-notify: .* --set kn-notify=<tag>"):
            d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None, phase=2)

    def test_pin_without_phase_keeps_the_files_phase(self) -> None:
        self.repo.add(PHASE_FILES)
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        # A file without `phase` stays a Phase 1 file: its services, Phase 1's infrastructure.
        self.assertEqual(self.pin(copy.deepcopy(self.data)), self.data)
        # A Phase 2 file stays Phase 2, its name kept, through the dump too.
        self.notify()
        current = copy.deepcopy(self.data)
        current["phase"] = 2
        current["services"]["kn-notify"] = {"repo": "kelta-io/kn-notify", "tag": "v5.0.0", "commit": C["i"],
                                            "image": f"ghcr.io/kelta-io/kn-notify@{DIGEST['i']}"}
        pinned = self.pin(copy.deepcopy(current))
        self.assertEqual((pinned["phase"], pinned["name"]), (2, "phase-1"))
        self.assertEqual(sorted(pinned["services"]), sorted(current["services"]))
        self.assertEqual(sorted(pinned["infrastructure"]), ["mailpit", "nats", "postgres"])
        self.assertEqual(d.yaml.safe_load(d.dump(pinned))["phase"], 2)

    def test_the_pin_command_passes_its_phase(self) -> None:
        self.repo.add(PHASE_FILES)
        self.notify()
        pinned = d.pin(copy.deepcopy(self.data), {}, self.sources, self.repo.root, log=lambda _: None, phase=3)
        path = self.repo.root / "distribution.yaml"
        path.write_text(d.dump(self.data))
        calls = []

        def fake_pin(current, sets, sources, *, name, log, phase, node_sdk):
            calls.append((current["name"], name, phase, node_sdk))
            return pinned

        stdout = io.StringIO()
        with mock.patch.object(d, "pin", fake_pin), mock.patch.object(d, "LiveSources", lambda cache: None), \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(d.main(["--file", str(path), "pin", "--phase", "3", "--node-artifact", "7:70"]), 0)
            self.assertEqual(d.main(["--file", str(path), "pin", "--node-artifact", "7:x"]), 1)
        with contextlib.redirect_stdout(stdout):
            self.assertEqual(d.main(["--file", str(path), "get", "phase"]), 0)
        self.assertEqual(calls, [("phase-1", None, 3, {"runId": 7, "artifactId": 70})])
        self.assertEqual(stdout.getvalue(), "3\n")


def sha(text: str) -> str:
    return d.hashlib.sha256(text.encode()).hexdigest()


class CliFilesTest(unittest.TestCase):
    """Spec p5/19 C23: kn-cli's `files` pin each target's binary; check proves the image serves them."""

    VERSION = "0.1.0"
    IMAGE = f"ghcr.io/kelta-io/kn-cli@{DIGEST['i']}"

    def setUp(self) -> None:
        self.sources, self.data = world()
        self.repo = Repo()
        self.addCleanup(self.repo.close)
        self.sources.tags[("kelta-io/kn-cli", f"v{self.VERSION}")] = C["i"]
        self.sources.images[("ghcr.io/kelta-io/kn-cli", C["i"])] = DIGEST["i"]
        self.sources.trees[("kelta-io/kn-cli", C["i"])] = {
            "package.json": '{"dependencies": {"@kn/sdk": "git+ssh://git@github.com/kelta-io/kn-sdk-web.git#v1&path:/packages/sdk"}}'
        }
        self.serve({target: f"binary for {target}" for target in d.CLI_TARGETS})
        self.data["services"]["kn-cli"] = {
            "repo": "kelta-io/kn-cli", "tag": f"v{self.VERSION}", "commit": C["i"], "image": self.IMAGE,
            "files": {t: {"sha256": sha(f"binary for {t}"), "size": len(f"binary for {t}")} for t in d.CLI_TARGETS},
        }

    def serve(self, binaries: dict[str, str], manifest_override: dict[str, str] | None = None, sums_override: dict[str, str] | None = None) -> None:
        """The image's /cli/ files: one binary per target, its manifest and SHA256SUMS (digests as
        the binaries', unless overridden)."""
        root = d.CLI_ROOT
        tree: dict[str, d.ImageFile] = {}
        targets = {}
        sums = []
        for target, content in binaries.items():
            path = f"releases/{self.VERSION}/kelta-{target}"
            tree[root + path] = d.ImageFile(sha(content), len(content))
            digest = (manifest_override or {}).get(target, sha(content))
            targets[target] = {"path": f"/cli/{path}", "sha256": digest, "size": len(content)}
            sums.append(f"{(sums_override or {}).get(target, sha(content))}  kelta-{target}")
        manifest = json.dumps({"manifestVersion": 1, "version": self.VERSION, "commit": C["i"], "builtAt": "2026-11-15T00:00:00Z", "targets": targets})
        tree[root + "manifest.json"] = d.ImageFile(sha(manifest), len(manifest), manifest)
        text = "\n".join(sums) + "\n"
        tree[root + "SHA256SUMS"] = d.ImageFile(sha(text), len(text), text)
        self.sources.image_trees[self.IMAGE] = tree

    def problems(self) -> list[str]:
        return d.check(self.data, self.sources, self.repo.root, log=lambda _: None)

    def test_kn_cli_files_pinned_from_the_manifest(self) -> None:
        current = copy.deepcopy(self.data)
        del current["services"]["kn-cli"]["files"]
        self.sources.main["kelta-io/kn-dev"] = [C["h"]]
        pinned = d.pin(current, {}, self.sources, self.repo.root, log=lambda _: None)
        self.assertEqual(pinned["services"]["kn-cli"]["files"], self.data["services"]["kn-cli"]["files"])
        written = d.yaml.safe_load(d.dump(pinned))
        self.assertEqual(written["services"]["kn-cli"], pinned["services"]["kn-cli"])
        self.assertEqual(d.cli_files_problems(written, self.sources), [])
        self.assertEqual(d.schema_problems(written), [])

    def test_a_consistent_image_passes(self) -> None:
        self.assertEqual(d.cli_files_problems(self.data, self.sources), [])

    def test_check_fails_on_a_changed_digest(self) -> None:
        # A rebuilt binary the manifest still names with the pinned digest.
        binaries = {t: f"binary for {t}" for t in d.CLI_TARGETS}
        binaries["linux-x64"] = "a rebuilt binary"
        self.serve(binaries, manifest_override={"linux-x64": sha("binary for linux-x64")}, sums_override={"linux-x64": sha("binary for linux-x64")})
        found = self.problems()
        self.assertTrue(any("/cli/releases/0.1.0/kelta-linux-x64 is" in p for p in found), found)

    def test_check_fails_when_the_manifest_or_sha256sums_differ_from_the_pin(self) -> None:
        self.serve({t: f"binary for {t}" for t in d.CLI_TARGETS}, sums_override={"darwin-arm64": "0" * 64})
        self.assertTrue(any("SHA256SUMS names kelta-darwin-arm64" in p for p in self.problems()))
        self.data["services"]["kn-cli"]["files"]["linux-arm64"]["sha256"] = "1" * 64
        found = self.problems()
        self.assertTrue(any("the manifest's linux-arm64" in p for p in found), found)

    def test_a_missing_target_or_pin_fails(self) -> None:
        self.serve({t: f"binary for {t}" for t in d.CLI_TARGETS if t != "darwin-arm64"})
        self.assertTrue(any("targets are" in p for p in d.cli_files_problems(self.data, self.sources)))
        del self.data["services"]["kn-cli"]["files"]
        self.assertTrue(any("run pin" in p for p in d.cli_files_problems(self.data, self.sources)))

    def test_the_manifest_names_the_pinned_tag_and_commit(self) -> None:
        self.data["services"]["kn-cli"]["tag"] = "v0.2.0"
        self.assertTrue(any("the image's manifest names 0.1.0" in p for p in d.cli_files_problems(self.data, self.sources)))


class PartsTest(unittest.TestCase):
    def test_env_names_every_service_image(self) -> None:
        _, data = world()
        lines = d.env_lines(data)
        self.assertEqual(
            [line.split("=", 1)[0] for line in lines],
            ["export KN_IMAGE", "export KN_CORE_IMAGE", "export KN_IDENTITY_IMAGE", "export KN_EDGE_IMAGE", "export KN_SHELL_IMAGE"],
        )
        self.assertIn(f"export KN_CORE_IMAGE=ghcr.io/kelta-io/kn-core@{DIGEST['a']}", lines)

    def test_an_annotated_tag_peels_to_its_commit(self) -> None:
        # P3 finding (b): the kn-* repos mix annotated and lightweight tags.
        annotated = f"{C['a']}\trefs/tags/v1\n{C['b']}\trefs/tags/v1^{{}}\n"
        self.assertEqual(d.parse_ls_remote(annotated, "v1"), C["b"])
        self.assertEqual(d.parse_ls_remote(f"{C['c']}\trefs/tags/v1\n", "v1"), C["c"])
        self.assertIsNone(d.parse_ls_remote("", "v1"))

    def test_cargo_deps_read_patches_and_skip_other_owners(self) -> None:
        text = cargo(("a", "kn-core", "v1"), patch=("pingora", "0.9.0-kn.3")) + textwrap.dedent(
            """
            [dev-dependencies]
            other = { git = "https://github.com/someone/else", tag = "v1" }
            byrev = { git = "https://github.com/kelta-io/kn-sdk-rust.git", rev = "abc" }
            """
        )
        deps = [(dep.repo, dep.kind, dep.ref) for dep in d.cargo_deps(text, "x")]
        self.assertEqual(
            sorted(deps),
            [("kelta-io/kn-core", "tag", "v1"), ("kelta-io/kn-sdk-rust", "rev", "abc"), ("kelta-io/pingora", "tag", "0.9.0-kn.3")],
        )

    def test_npm_deps_read_every_git_form(self) -> None:
        text = """{"dependencies": {
          "a": "git+ssh://git@github.com/kelta-io/kn-sdk-web.git#v1&path:/packages/sdk",
          "b": "github:kelta-io/kn-ui#v2",
          "c": "git+https://github.com/kelta-io/kn-blocks.git#v3",
          "d": "^1.0.0"}}"""
        deps = [(dep.repo, dep.ref) for dep in d.npm_deps(text, "x")]
        self.assertEqual(deps, [("kelta-io/kn-sdk-web", "v1"), ("kelta-io/kn-ui", "v2"), ("kelta-io/kn-blocks", "v3")])

    def test_compose_tags_read_as_their_values(self) -> None:
        repo = Repo()
        self.addCleanup(repo.close)
        infra, problems = d.compose_infrastructure(repo.root)
        self.assertEqual(problems, [])
        self.assertEqual(sorted(infra), ["nats", "postgres"])
        self.assertEqual(d.compose_build_refs(repo.root), {"kelta-io/kn-shell": "v4.0.0"})

    def test_the_checked_in_file_matches_its_schema(self) -> None:
        if d.DEFAULT_FILE.exists():
            self.assertEqual(d.schema_problems(d.load_file(d.DEFAULT_FILE)), [])



class FetchRetryTest(unittest.TestCase):
    """An intermittently refused SSH connection is retried; other failures are not."""

    def sources(self, outcomes):
        sources = d.LiveSources(Path("/nonexistent"))
        calls = []

        def run(args, cwd=None, check=True):
            calls.append(args)
            outcome = outcomes[len(calls) - 1]
            if outcome is not None:
                raise d.Problem(outcome)

        return sources, calls, run

    def fetch(self, outcomes):
        sources, calls, run = self.sources(outcomes)
        with mock.patch.object(d, "_run", run), mock.patch.object(d.time, "sleep") as sleep:
            try:
                sources._fetch("o/r", "a" * 40, Path("/x"))
                error = None
            except d.Problem as e:
                error = str(e)
        return error, len(calls), sleep.call_count

    def test_retries_a_refused_connection_then_succeeds(self):
        refused = "git fetch -q …: fatal: Could not read from remote repository."
        self.assertEqual(self.fetch([refused, refused, None]), (None, 3, 2))

    def test_gives_up_after_the_last_attempt_and_names_the_commit(self):
        refused = "git fetch -q …: fatal: Could not read from remote repository."
        error, calls, _ = self.fetch([refused] * 8)
        self.assertEqual(calls, 8)
        self.assertIn("fetching o/r@aaaaaaaaaaaa failed", error)

    def test_other_failures_are_not_retried(self):
        error, calls, sleeps = self.fetch(["git fetch -q …: fatal: not our ref"])
        self.assertEqual((calls, sleeps), (1, 0))
        self.assertIn("not our ref", error)

if __name__ == "__main__":
    unittest.main()


class CiLogTest(unittest.TestCase):
    """The CI-log fallback takes the digest of the job that pushed this image, not another one."""

    def test_two_images_of_one_commit_get_their_own_digests(self):
        commit = "c" * 40
        logs = {
            "1": f"pushing ghcr.io/kelta-io/kn-module-stub:{commit}\n {commit}: digest: sha256:{'1' * 64} size: 3229\n",
            "2": f"pushing ghcr.io/kelta-io/kn-conformance:{commit}\n {commit}: digest: sha256:{'2' * 64} size: 3022\n",
        }
        runs = json.dumps({"workflow_runs": [{"id": 9}]})
        jobs = json.dumps({"jobs": [
            {"id": 1, "name": "stub / Image", "conclusion": "success"},
            {"id": 2, "name": "conformance / Image", "conclusion": "success"},
        ]})

        def run(args, capture_output=True, text=True, timeout=None):
            path = args[2]
            out = runs if "/runs?" in path else jobs if path.endswith("jobs?per_page=100") else logs[path.split("/")[-2]]
            return mock.Mock(returncode=0, stdout=out)

        sources = d.LiveSources(Path("/nonexistent"))
        with mock.patch.object(d.shutil, "which", return_value="/usr/bin/gh"), mock.patch.object(d.subprocess, "run", run):
            stub = sources._from_ci_log("kelta-io/kn-sdk-rust", commit, "ghcr.io/kelta-io/kn-module-stub")
            kit = sources._from_ci_log("kelta-io/kn-sdk-rust", commit, "ghcr.io/kelta-io/kn-conformance")
            kn = sources._from_ci_log("kelta-io/kn-sdk-rust", commit, "ghcr.io/kelta-io/kn")
        self.assertEqual(stub, (f"sha256:{'1' * 64}", True))
        self.assertEqual(kit, (f"sha256:{'2' * 64}", True))
        self.assertEqual(kn, (None, True))
