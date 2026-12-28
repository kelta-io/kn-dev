"""Tests of scripts/distribution.py (spec ops/monorepo D8, T11): one fixture per `check` failure,
the pin rules (the newest main commit with a complete image set, `builtFrom`, modules by tag) and
`env`, for the current form, and that the multi-repository form stays readable.

    python3 -m unittest discover -s scripts -p 'test_*.py'

No network: kn-dev's history, the modules' repos and the registry are a fake (FakeSources).
"""

from __future__ import annotations

import contextlib
import copy
import io
import json
import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import distribution as d  # noqa: E402

C = {name: (str(i) * 40)[:40] for i, name in enumerate("abcdefghij")}
DIGEST = {name: "sha256:" + (str(i) * 64)[:64] for i, name in enumerate("abcdefghij")}
PW = "mcr.microsoft.com/playwright:v1.64.1-noble@sha256:" + "f" * 64
SELF = "kelta-io/kn-dev"
IMAGES = ("kn", "kn-core", "kn-shell")
# kn-dev's main, newest first: e is the platform commit, c an older one, a older still.
MAIN = [C["e"], C["d"], C["c"], C["b"], C["a"]]
# The last old-form (schema 1) file, as kn-dev main held it before the Phase 5 pin: the history form
# that check refuses and env/get/stack-files still read.
LEGACY_FILE = Path(__file__).resolve().parent / "testdata" / "distribution-phase-4.yaml"


def digest_of(name: str, commit: str) -> str:
    return "sha256:" + d.hashlib.sha256(f"{name}@{commit}".encode()).hexdigest()


class FakeSources:
    def __init__(self) -> None:
        self.main = list(MAIN)
        self.images: dict[tuple[str, str], str] = {}
        self.labels: dict[str, tuple[str, str]] = {}  # digest -> (source repo, revision)
        self.changes: dict[tuple[str, str], list[str]] = {}
        self.tags: dict[tuple[str, str], str] = {}
        self.trees: dict[tuple[str, str], dict[str, str]] = {}
        self.image_trees: dict[str, dict[str, d.ImageFile]] = {}

    def build(self, name: str, at: str, *tagged: str) -> str:
        """An image built from `at`, pushed as `:<at>` and re-tagged `:<t>` for each later commit."""
        digest = digest_of(name, at)
        self.labels[digest] = (SELF, at)
        for ref in (at, *tagged):
            self.images[(d.repository(name), ref)] = digest
        return digest

    def history(self, branch: str, limit: int) -> list[str]:
        assert branch == "main"
        return self.main[:limit]

    def is_ancestor(self, older: str, newer: str) -> bool:
        return older in self.main and newer in self.main and self.main.index(older) >= self.main.index(newer)

    def changed(self, older: str, newer: str) -> list[str]:
        return self.changes.get((older, newer), [])

    def peel(self, repo: str, tag: str) -> str | None:
        return self.tags.get((repo, tag))

    def files(self, repo: str, commit: str) -> list[str]:
        return sorted(self.trees.get((repo, commit), {}))

    def read(self, repo: str, commit: str, path: str) -> str | None:
        return self.trees.get((repo, commit), {}).get(path)

    def digest(self, name: str, ref: str) -> tuple[str | None, str]:
        found = self.images.get((name, ref))
        return (found, "registry") if found else (None, d.NO_IMAGE)

    def provenance(self, image: str, repo: str) -> dict:
        source, revision = self.labels[d.image_digest(image)]
        if source != repo:
            raise d.Problem("image source label does not match its repository")
        return {"revision": revision, "source": f"https://github.com/{repo}"}

    def image_files(self, image: str, prefix: str) -> dict[str, d.ImageFile]:
        return {k.removeprefix(prefix): v for k, v in self.image_trees.get(image, {}).items() if k.startswith(prefix)}


BILLING_CARGO = """\
[workspace.dependencies]
kn-module = { git = "https://github.com/kelta-io/kn-sdk-rust", tag = "v0.40.0" }
kn-db = { git = "https://github.com/kelta-io/kn-sdk-rust", tag = "v0.40.0" }
serde = "1"
"""


def billing_lock(kind: str = "tag", ref: str = "v0.40.0", commit: str = C["g"]) -> str:
    return textwrap.dedent(
        f"""\
        [[package]]
        name = "kn-module"
        version = "0.40.0"
        source = "git+https://github.com/kelta-io/kn-sdk-rust?{kind}={ref}#{commit}"
        """
    )


def world() -> tuple[FakeSources, dict]:
    """A consistent platform at commit e: kn and kn-core built there, kn-shell re-tagged since c;
    kn-billing v0.2.1 on the kn-sdk-rust mirror's v0.40.0."""
    s = FakeSources()
    images = {
        "kn": {"digest": s.build("kn", C["e"]), "builtFrom": C["e"]},
        "kn-core": {"digest": s.build("kn-core", C["e"]), "builtFrom": C["e"]},
        "kn-shell": {"digest": s.build("kn-shell", C["c"], C["d"], C["e"]), "builtFrom": C["c"]},
    }
    s.tags[("kelta-io/kn-billing", "v0.2.1")] = C["h"]
    s.tags[("kelta-io/kn-sdk-rust", "v0.40.0")] = C["g"]
    s.images[("ghcr.io/kelta-io/kn-billing", C["h"])] = DIGEST["h"]
    s.trees[("kelta-io/kn-billing", C["h"])] = {"Cargo.toml": BILLING_CARGO, "Cargo.lock": billing_lock()}
    s.images[("mcr.microsoft.com/playwright", "v1.64.1-noble")] = "sha256:" + "f" * 64
    data = {
        "schema": 2,
        "phase": 4,
        "name": "phase-4",
        "platform": {"commit": C["e"]},
        "images": images,
        "modules": {"kn-billing": {"repo": "kelta-io/kn-billing", "tag": "v0.2.1", "commit": C["h"], "digest": DIGEST["h"]}},
        "infrastructure": {"nats": f"nats:2@sha256:{'1' * 64}", "postgres": f"postgres:15@sha256:{'2' * 64}"},
        "gate": {"playwright": PW},
    }
    return s, data


COMPOSE = """\
include: [compose/infra.yaml]
services:
  kn:
    image: ${KN_IMAGE:?run distribution.py env}
  kn-shell:
    image: ${KN_SHELL_IMAGE:?run distribution.py env}
  kn-billing:
    image: ${KN_BILLING_IMAGE:?run distribution.py env}
"""
INFRA = f"""\
services:
  postgres:
    image: postgres:15@sha256:{"2" * 64}
    ports: !reset []
  nats:
    image: nats:2@sha256:{"1" * 64}
"""
AFFECTS = "\n".join(f'[images.{name}]\ndockerfile = "{name}/Dockerfile"' for name in IMAGES) + "\n"
ACCEPTANCE = {
    "api/package.json": '{"devDependencies": {"@playwright/test": "1.64.1"}}',
    "ui/package.json": '{"devDependencies": {"@playwright/test": "^1.64.1"}}',
    "ui/package-lock.json": '{"packages": {"node_modules/@playwright/test": {"version": "1.64.1"}}}',
    "gate/package.json": '{"devDependencies": {}}',
}


class Repo:
    """A kn-dev root in a temporary folder: affects.toml, compose files and acceptance/ manifests."""

    def __init__(self, compose: str = COMPOSE) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.add({"compose.yaml": compose, "compose/infra.yaml": INFRA, "monorepo/affects.toml": AFFECTS})
        self.add({f"acceptance/{path}": text for path, text in ACCEPTANCE.items()})

    def add(self, files: dict[str, str]) -> None:
        for path, text in files.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(text)

    def close(self) -> None:
        self._tmp.cleanup()


class Base(unittest.TestCase):
    def setUp(self) -> None:
        self.sources, self.data = world()
        self.repo = Repo()
        self.addCleanup(self.repo.close)
        # No input of an unchanged image changed (scripts/affected.py is tested on its own).
        patcher = mock.patch.object(d, "rebuilt_by", side_effect=self.rebuilt_by)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.rebuilt: dict[str, str] = {}

    def rebuilt_by(self, paths: list[str], image: str, root: Path, span: object = None) -> str | None:
        return self.rebuilt.get(image)

    def problems(self) -> list[str]:
        return d.check(self.data, self.sources, self.repo.root, log=lambda _: None)

    def assertProblem(self, fragment: str) -> None:
        found = self.problems()
        self.assertTrue(any(fragment in p for p in found), f"no problem with {fragment!r} in {found}")


class CheckTest(Base):
    def test_a_consistent_file_passes(self) -> None:
        self.assertEqual(self.problems(), [])

    def test_the_schema_refuses_a_digestless_image_and_an_unknown_key(self) -> None:
        self.data["images"]["kn"]["digest"] = "latest"
        self.assertProblem("schema: images.kn.digest")
        self.data["images"]["kn"]["digest"] = DIGEST["a"]
        self.data["libraries"] = {}
        self.assertProblem("schema: (top)")

    def test_a_phase_5_file_must_be_the_current_form(self) -> None:
        legacy = d.load_file(LEGACY_FILE)
        self.assertEqual(d.schema_problems(legacy), [], "the checked-in history form stays valid")
        legacy["phase"] = 5
        self.assertTrue(any("platform" in p for p in d.schema_problems(legacy)))

    def test_the_old_form_is_history_and_not_checked(self) -> None:
        self.data = d.load_file(LEGACY_FILE)
        self.assertProblem("is history")

    def test_every_image_of_affects_toml_is_pinned_and_no_other(self) -> None:
        del self.data["images"]["kn-core"]
        self.assertProblem("images.kn-core: monorepo/affects.toml builds it")
        self.data["images"]["kn-other"] = {"digest": DIGEST["a"], "builtFrom": C["e"]}
        self.assertProblem("images.kn-other: not an image")

    def test_an_image_whose_commit_tag_has_another_digest_fails(self) -> None:
        self.data["images"]["kn"]["digest"] = DIGEST["a"]
        self.assertProblem(f"ghcr.io/kelta-io/kn:{C['e']} is {digest_of('kn', C['e'])}")

    def test_a_missing_commit_tag_fails(self) -> None:
        del self.sources.images[("ghcr.io/kelta-io/kn-shell", C["e"])]
        self.assertProblem("is unresolved (no such image)")

    def test_the_revision_label_is_built_from(self) -> None:
        self.data["images"]["kn-shell"]["builtFrom"] = C["d"]
        self.assertProblem(f"images.kn-shell: built from {C['c']} (revision label)")

    def test_a_foreign_source_label_fails(self) -> None:
        self.sources.labels[self.data["images"]["kn"]["digest"]] = ("kelta-io/elsewhere", C["e"])
        self.assertProblem("images.kn: image source label")

    def test_built_from_must_be_an_ancestor(self) -> None:
        stray = "f" * 40
        digest = self.sources.build("kn-shell", stray, C["e"])
        self.data["images"]["kn-shell"] = {"digest": digest, "builtFrom": stray}
        self.assertProblem("is not an ancestor")

    def test_a_retagged_image_whose_inputs_changed_fails(self) -> None:
        self.sources.changes[(C["c"], C["e"])] = ["kn-shell/src/main.ts"]
        self.rebuilt["kn-shell"] = "package kn-shell is affected"
        self.assertProblem("images.kn-shell: built from 222222222222, but its inputs changed")

    def test_the_tag_prefix_names_the_rehearsals_tags(self) -> None:
        with mock.patch.dict(os.environ, {"KN_IMAGE_TAG_PREFIX": "rehearsal-"}):
            self.assertProblem(f"ghcr.io/kelta-io/kn:rehearsal-{C['e']} is unresolved")

    def test_a_module_tag_that_moved_fails(self) -> None:
        self.sources.tags[("kelta-io/kn-billing", "v0.2.1")] = C["i"]
        self.assertProblem(f"modules.kn-billing: kelta-io/kn-billing v0.2.1 is {C['i']}")

    def test_a_module_image_with_another_digest_fails(self) -> None:
        self.data["modules"]["kn-billing"]["digest"] = DIGEST["a"]
        self.assertProblem("modules.kn-billing: ghcr.io/kelta-io/kn-billing")

    def test_a_module_builds_on_a_released_mirror_tag_only(self) -> None:
        tree = self.sources.trees[("kelta-io/kn-billing", C["h"])]
        tree["Cargo.toml"] = BILLING_CARGO.replace('tag = "v0.40.0" }\nkn-db', f'rev = "{C["g"]}" }}\nkn-db')
        self.assertProblem("names kelta-io/kn-sdk-rust by rev")
        tree["Cargo.toml"] = BILLING_CARGO.replace("v0.40.0", "v0.41.0")
        tree["Cargo.lock"] = billing_lock(ref="v0.41.0")
        self.assertProblem("kelta-io/kn-sdk-rust has no released tag v0.41.0")

    def test_a_module_lock_off_the_tags_commit_fails(self) -> None:
        self.sources.trees[("kelta-io/kn-billing", C["h"])]["Cargo.lock"] = billing_lock(commit=C["i"])
        self.assertProblem("Cargo.lock locks kelta-io/kn-sdk-rust tag v0.40.0")
        self.sources.trees[("kelta-io/kn-billing", C["h"])]["Cargo.lock"] = billing_lock(kind="rev", ref=C["g"])
        self.assertProblem("not a released tag's commit")

    def test_infrastructure_drift_fails(self) -> None:
        self.data["infrastructure"]["nats"] = f"nats:2@sha256:{'9' * 64}"
        self.assertProblem("infrastructure.nats: the compose files run")
        self.data["infrastructure"]["redis"] = f"redis@sha256:{'9' * 64}"
        self.assertProblem("infrastructure.redis: no compose file runs it")

    def test_an_image_variable_env_does_not_export_fails(self) -> None:
        del self.data["modules"]["kn-billing"]
        self.assertProblem("reads KN_BILLING_IMAGE, which `env` does not export")

    def test_playwright_drift_fails(self) -> None:
        self.data["gate"]["playwright"] = PW.replace("v1.64.1", "v1.65.0")
        self.assertProblem("gate.playwright: the image is 1.65.0")

    def test_the_probes_kn_notify_manifest_carries_the_in_tree_version(self) -> None:
        self.data["images"]["kn-notify"] = {"digest": DIGEST["a"], "builtFrom": C["e"]}
        self.repo.add({
            "kn-protocol/modules/kn-notify/kn-module.json": '{"version": "2.1.0"}',
            "acceptance/modules/conformance/inputs/kn-notify/kn-module.json": '{"version": "2.0.5"}',
        })
        self.assertEqual(d.notify_manifest_problems(self.data, self.repo.root),
                         [f"{d.NOTIFY_MANIFEST}: version 2.0.5, but {d.NOTIFY_SOURCE} is 2.1.0: copy it from there"])

    def test_the_probes_kn_mcp_and_kn_observability_copies_are_kn_protocols_files(self) -> None:
        self.data["phase"] = 5
        for module in ("kn-mcp", "kn-observability"):
            self.data["images"][module] = {"digest": DIGEST["a"], "builtFrom": C["e"]}
        self.repo.add({
            "kn-protocol/modules/kn-mcp/kn-module.json": '{"version": "1.2.0"}',
            "kn-protocol/modules/kn-mcp/kn-package.json": '{"files": []}',
            "acceptance/modules/conformance/inputs/kn-mcp/kn-module.json": '{"version": "1.2.0"}',
            "acceptance/modules/conformance/inputs/kn-mcp/kn-package.json": '{"files": []}',
            "kn-protocol/modules/kn-observability/kn-module.json": '{"version": "1.1.0"}',
            "kn-protocol/modules/kn-observability/kn-package.json": '{"files": []}',
            "kn-protocol/modules/kn-observability/ui/ui-manifest.json": '{"a": 2}',
            "acceptance/modules/conformance/inputs/kn-observability/kn-module.json": '{"version": "1.0.0"}',
            "acceptance/modules/conformance/inputs/kn-observability/ui/ui-manifest.json": '{"a": 1}',
        })
        copy = Path("acceptance/modules/conformance/inputs/kn-observability")
        source = Path("kn-protocol/modules/kn-observability")
        self.assertEqual(d.native_copy_problems(self.data, self.repo.root), [
            f"{copy}: no kn-package.json: copy it from {source}",
            f"{copy / 'kn-module.json'}: differs from {source / 'kn-module.json'}: copy it from there",
            f"{copy / 'ui/ui-manifest.json'}: differs from {source / 'ui/ui-manifest.json'}: copy it from there",
        ])
        self.data["phase"] = 4
        self.assertEqual(d.native_copy_problems(self.data, self.repo.root), [])


OIDF = {
    "SUITE_SERVER_IMAGE": f"registry.gitlab.com/openid/conformance-suite:release-v5.3.4@sha256:{'3' * 64}",
    "SUITE_NGINX_IMAGE": f"registry.gitlab.com/openid/conformance-suite/nginx:release-v5.3.4@sha256:{'4' * 64}",
    "MONGO_IMAGE": f"mongo:6.0.13@sha256:{'5' * 64}",
}


def oidf_compose(images: dict[str, str]) -> str:
    return "x-kn-phase: 5\nservices:\n" + "".join(
        f"  {svc}:\n    image: {images[var]}\n    profiles: [oidf]\n" for svc, var in d.OIDF_IMAGES.items()
    )


def pins_env(images: dict[str, str]) -> str:
    return "# The suite.\nSUITE_RELEASE=release-v5.3.4\n" + "".join(f"{k}={v}\n" for k, v in images.items()) + 'RUNNER_PACKAGES="httpx==0.28.1"\n'


class OidfPinsTest(Base):
    """Spec p5/23 C8: the OIDF suite's images (compose/oidf.yaml) are infrastructure entries at
    kn-identity/conformance/pins.env's digests, and neither check nor pin accepts a drift."""

    def setUp(self) -> None:
        super().setUp()
        self.repo.add({"compose/oidf.yaml": oidf_compose(OIDF), str(d.OIDF_PINS): pins_env(OIDF)})
        self.data["phase"], self.data["name"] = 5, "phase-5"
        self.data["infrastructure"].update({svc: OIDF[var] for svc, var in d.OIDF_IMAGES.items()})

    def pin(self) -> dict:
        return d.pin(self.data, self.sources, self.repo.root, log=lambda _: None)

    def test_the_oidf_suite_images_are_pinned_at_pins_envs_digests(self) -> None:
        self.assertEqual(self.problems(), [])
        pinned = self.pin()["infrastructure"]
        self.assertEqual({svc: pinned[svc] for svc in d.OIDF_IMAGES}, {svc: OIDF[var] for svc, var in d.OIDF_IMAGES.items()})

    def test_a_pins_env_drift_fails_check_and_pin(self) -> None:
        moved = dict(OIDF, SUITE_SERVER_IMAGE=OIDF["SUITE_SERVER_IMAGE"].replace("3" * 64, "6" * 64))
        self.repo.add({str(d.OIDF_PINS): pins_env(moved)})
        self.assertProblem("infrastructure.oidf-server: registry.gitlab.com/openid/conformance-suite:release-v5.3.4@sha256:333")
        self.assertProblem(f"pins SUITE_SERVER_IMAGE={moved['SUITE_SERVER_IMAGE']}")
        with self.assertRaisesRegex(d.Problem, "infrastructure.oidf-server"):
            self.pin()

    def test_a_missing_pin_or_pins_env_fails(self) -> None:
        del self.data["infrastructure"]["oidf-mongo"]
        self.assertProblem("infrastructure.oidf-mongo: the compose files run mongo:6.0.13")
        self.assertProblem("infrastructure.oidf-mongo: not pinned, but")
        (self.repo.root / d.OIDF_PINS).unlink()
        self.assertProblem(f"{d.OIDF_PINS}: missing")

    def test_the_front_shares_the_suites_nginx(self) -> None:
        front = "  oidf-front:\n    image: {}\n    profiles: [oidf]\n"
        self.repo.add({"compose/oidf.yaml": oidf_compose(OIDF) + front.format(OIDF["SUITE_NGINX_IMAGE"])})
        self.assertEqual(self.problems(), [])
        self.repo.add({"compose/oidf.yaml": oidf_compose(OIDF) + front.format("nginx:1@sha256:444")})
        self.assertProblem("oidf-front runs another image than oidf-nginx")

    def test_a_phase_4_file_runs_no_oidf_image(self) -> None:
        self.data["phase"], self.data["name"] = 4, "phase-4"
        for svc in d.OIDF_IMAGES:
            del self.data["infrastructure"][svc]
        self.assertEqual(self.problems(), [])

    def test_kn_devs_compose_file_runs_pins_envs_images(self) -> None:
        infra, problems = d.compose_infrastructure(d.ROOT, 5)
        self.assertEqual(problems, [])
        self.assertEqual(d.oidf_problems(infra, d.ROOT), [])
        self.assertEqual(sorted(svc for svc in infra if svc.startswith("oidf-")), sorted(d.OIDF_IMAGES))


class PinTest(Base):
    def pin(self, current=None, **kwargs) -> dict:
        return d.pin(current, self.sources, self.repo.root, log=lambda _: None, **kwargs)

    def test_a_repin_of_a_consistent_platform_is_the_same_file(self) -> None:
        self.assertEqual(self.pin(self.data), self.data)

    def test_the_commit_is_the_newest_with_a_complete_image_set(self) -> None:
        newer = "9" * 40
        self.sources.main.insert(0, newer)
        self.sources.build("kn", newer)  # kn-core and kn-shell not pushed yet
        self.assertEqual(self.pin(self.data)["platform"]["commit"], C["e"])

    def test_commit_selects_one_and_refuses_an_incomplete_set(self) -> None:
        self.sources.build("kn", C["d"])
        self.sources.build("kn-core", C["d"])
        pinned = self.pin(self.data, commit=C["d"])
        self.assertEqual(pinned["platform"]["commit"], C["d"])
        self.assertEqual(pinned["images"]["kn-shell"]["builtFrom"], C["c"])
        with self.assertRaisesRegex(d.Problem, "has no complete image set: no kn, kn-core"):
            self.pin(self.data, commit=C["b"])

    def test_an_image_built_off_main_is_refused(self) -> None:
        self.sources.build("kn-core", "f" * 40, C["e"])
        with self.assertRaisesRegex(d.Problem, "not an ancestor"):
            self.pin(self.data)

    def test_modules_come_from_the_old_forms_services_and_module_overrides(self) -> None:
        legacy = {"schema": 1, "phase": 4, "name": "phase-4", "services": {
            "kn-billing": {"repo": "kelta-io/kn-billing", "tag": "v0.2.1", "commit": C["a"], "image": "x"},
        }, "gate": {"playwright": PW}}
        self.assertEqual(self.pin(legacy, phase=4), self.data)
        self.sources.tags[("kelta-io/kn-billing", "v0.3.0")] = C["i"]
        self.sources.images[("ghcr.io/kelta-io/kn-billing", C["i"])] = DIGEST["i"]
        moved = self.pin(self.data, modules={"kn-billing": "v0.3.0"})["modules"]["kn-billing"]
        self.assertEqual((moved["tag"], moved["commit"], moved["digest"]), ("v0.3.0", C["i"], DIGEST["i"]))
        with self.assertRaisesRegex(d.Problem, "--module names no module"):
            self.pin(self.data, modules={"kn-core": "v1"})
        with self.assertRaisesRegex(d.Problem, "no tag is known"):
            self.pin(None)

    def test_the_version_stays_with_its_commit(self) -> None:
        released = self.pin(self.data, version="2026.11.1")
        self.assertEqual(released["platform"], {"commit": C["e"], "version": "2026.11.1"})
        self.assertEqual(self.pin(released)["platform"]["version"], "2026.11.1")
        self.sources.build("kn", C["d"])
        self.sources.build("kn-core", C["d"])
        self.assertNotIn("version", self.pin(released, commit=C["d"])["platform"])

    def test_phase_names_the_file(self) -> None:
        pinned = self.pin(self.data, phase=5)
        self.assertEqual((pinned["phase"], pinned["name"]), (5, "phase-5"))

    def test_dump_round_trips_and_matches_the_schema(self) -> None:
        pinned = self.pin(self.data, version="2026.11.1")
        written = d.yaml.safe_load(d.dump(pinned))
        self.assertEqual(written, pinned)
        self.assertEqual(d.schema_problems(written), [])
        self.assertEqual(d.check(written, self.sources, self.repo.root, log=lambda _: None), [])
        pinned["modules"] = {}
        self.assertEqual(d.yaml.safe_load(d.dump(pinned))["modules"], {})


# Spec p6/11 C5, C7: the Phase 6 gate overlay reads kn-alerting, the version before it (one repo,
# two keys) and kn-support, and runs MinIO, an infrastructure image only Phase 6 adds.
MINIO = f"minio/minio:RELEASE.2025-01-01@sha256:{'7' * 64}"
P6_GATE = f"""\
x-kn-phase: 6
services:
  kn-alerting:
    image: ${{KN_ALERTING_IMAGE:?run distribution.py env}}
  kn-alerting-previous:
    image: ${{KN_ALERTING_PREVIOUS_IMAGE:?run distribution.py env}}
  kn-support:
    image: ${{KN_SUPPORT_IMAGE:?run distribution.py env}}
  minio:
    image: {MINIO}
"""
ALERTING, ALERTING_PREVIOUS, SUPPORT = "a1" * 20, "a0" * 20, "5e" * 20
P6_TAGS = {"kn-alerting": "v0.2.0", "kn-alerting-previous": "v0.1.0", "kn-support": "v0.3.0"}


class ModuleGatesTest(Base):
    """Spec p6/11 C6, C7 and Q1: module keys that share a repo, `pin --phase 6`, the conformance
    targets' versions and the platform hash."""

    def setUp(self) -> None:
        super().setUp()
        self.repo.add({"compose/overlays/p6.gate.yaml": P6_GATE})
        for repo, tag, commit in (
            ("kelta-io/kn-alerting", "v0.2.0", ALERTING),
            ("kelta-io/kn-alerting", "v0.1.0", ALERTING_PREVIOUS),
            ("kelta-io/kn-support", "v0.3.0", SUPPORT),
        ):
            self.sources.tags[(repo, tag)] = commit
            self.sources.images[(f"ghcr.io/{repo}", commit)] = digest_of(repo, commit)

    def pin6(self) -> dict:
        return d.pin(self.data, self.sources, self.repo.root, phase=6, modules=P6_TAGS, log=lambda _: None)

    def test_pin_phase_6_takes_kn_alerting_its_previous_version_and_kn_support_from_the_overlays(self) -> None:
        pinned = self.pin6()
        self.assertEqual((pinned["phase"], pinned["name"]), (6, "phase-6"))
        self.assertEqual(sorted(pinned["modules"]), ["kn-alerting", "kn-alerting-previous", "kn-billing", "kn-support"])
        # No current entry: the repo is kelta-io/<key>, `-previous` removed.
        self.assertEqual(pinned["modules"]["kn-alerting-previous"], {
            "repo": "kelta-io/kn-alerting", "tag": "v0.1.0", "commit": ALERTING_PREVIOUS,
            "digest": digest_of("kelta-io/kn-alerting", ALERTING_PREVIOUS),
        })
        self.assertEqual(pinned["modules"]["kn-alerting"]["repo"], "kelta-io/kn-alerting")
        self.assertEqual(pinned["modules"]["kn-support"]["commit"], SUPPORT)
        self.assertEqual(pinned["infrastructure"]["minio"], MINIO)
        self.assertEqual(d.check(pinned, self.sources, self.repo.root, log=lambda _: None), [])
        # A phase 5 pin of the same checkout reads none of them.
        self.assertEqual(sorted(d.pin(self.data, self.sources, self.repo.root, phase=5, log=lambda _: None)["modules"]), ["kn-billing"])
        with self.assertRaisesRegex(d.Problem, "kelta-io/kn-alerting has no tag v9"):
            d.pin(self.data, self.sources, self.repo.root, phase=6, modules=dict(P6_TAGS, **{"kn-alerting-previous": "v9"}), log=lambda _: None)

    def test_two_module_keys_may_share_a_repo(self) -> None:
        pinned = self.pin6()
        self.assertEqual(d.schema_problems(pinned), [])
        images = d.pinned_images(pinned)
        self.assertEqual(images["kn-alerting"], f"ghcr.io/kelta-io/kn-alerting@{digest_of('kelta-io/kn-alerting', ALERTING)}")
        self.assertEqual(images["kn-alerting-previous"], f"ghcr.io/kelta-io/kn-alerting@{digest_of('kelta-io/kn-alerting', ALERTING_PREVIOUS)}")
        self.assertEqual(d.module_problems(pinned, self.sources), [])
        # Each key's digest is checked at its own commit of the shared repo.
        pinned["modules"]["kn-alerting-previous"]["digest"] = pinned["modules"]["kn-alerting"]["digest"]
        self.assertEqual(d.module_problems(pinned, self.sources), [
            f"modules.kn-alerting-previous: ghcr.io/kelta-io/kn-alerting:{ALERTING_PREVIOUS} is "
            f"{digest_of('kelta-io/kn-alerting', ALERTING_PREVIOUS)} (registry), not {digest_of('kelta-io/kn-alerting', ALERTING)}",
        ])

    def test_env_names_each_modules_variable_from_its_key(self) -> None:
        lines = d.env_lines(self.pin6())
        self.assertIn(f"export KN_ALERTING_IMAGE=ghcr.io/kelta-io/kn-alerting@{digest_of('kelta-io/kn-alerting', ALERTING)}", lines)
        self.assertIn(f"export KN_ALERTING_PREVIOUS_IMAGE=ghcr.io/kelta-io/kn-alerting@{digest_of('kelta-io/kn-alerting', ALERTING_PREVIOUS)}", lines)
        self.assertIn(f"export KN_SUPPORT_IMAGE=ghcr.io/kelta-io/kn-support@{digest_of('kelta-io/kn-support', SUPPORT)}", lines)
        self.assertIn(f"export KN_BILLING_IMAGE=ghcr.io/kelta-io/kn-billing@{DIGEST['h']}", lines)

    def test_a_conformance_target_s_version_is_the_pinned_module_s(self) -> None:
        pinned = self.pin6()
        target = d.CONFORMANCE_TARGETS / "kn-alerting.json"
        self.repo.add({str(target): json.dumps({"target": "kn-alerting", "moduleVersion": "0.2.0", "checks": {}})})
        self.assertEqual(d.conformance_target_problems(pinned, self.repo.root), [])
        self.repo.add({str(target): json.dumps({"target": "kn-alerting", "moduleVersion": "0.1.0", "checks": {}})})
        found = d.check(pinned, self.sources, self.repo.root, log=lambda _: None)
        self.assertEqual(found, [f"{target}: moduleVersion 0.1.0, but modules.kn-alerting pins v0.2.0: take the outcomes from its report at that tag"])
        # A target that records no version (kn-billing.json's form) and a module with no target pass.
        self.repo.add({str(target): "{}", str(d.CONFORMANCE_TARGETS / "kn-billing.json"): '{"checks": {}}'})
        self.assertEqual(d.conformance_target_problems(pinned, self.repo.root), [])
        self.repo.add({str(target): "[1]"})
        self.assertEqual(d.conformance_target_problems(pinned, self.repo.root), [f"{target}: not a JSON object"])

    def test_platform_hash_ignores_phase_6_additions(self) -> None:
        phase_5 = d.pin(self.data, self.sources, self.repo.root, phase=5, log=lambda _: None)
        phase_6 = self.pin6()
        root = self.repo.root
        base = d.platform_hash(phase_5, root, 5)
        self.assertRegex(base, r"^[0-9a-f]{64}$")
        self.assertEqual(d.platform_hash(phase_6, root, 5), base, "Phase 6's modules, MinIO and phase leave it alone")
        self.assertNotEqual(d.platform_hash(phase_6, root, 6), base, "at phase 6 its additions count")
        for change in (
            lambda x: x["images"]["kn-core"].update(digest=DIGEST["a"]),
            lambda x: x["platform"].update(commit=C["d"]),
            lambda x: x["modules"]["kn-billing"].update(digest=DIGEST["b"]),
            lambda x: x["infrastructure"].update(nats=f"nats:2@sha256:{'9' * 64}"),
            lambda x: x["gate"].update(playwright=PW.replace("f" * 64, "e" * 64)),
        ):
            changed = copy.deepcopy(phase_6)
            change(changed)
            self.assertNotEqual(d.platform_hash(changed, root, 5), base)
        # The canonical document, as inventory/gen/parity.py reproduces it.
        document = {
            "commit": C["e"],
            "images": {k: v["digest"] for k, v in phase_5["images"].items()},
            "modules": {"kn-billing": DIGEST["h"]},
            "infrastructure": dict(phase_5["infrastructure"]),
            "playwright": PW,
        }
        text = json.dumps(document, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        self.assertEqual(base, d.hashlib.sha256(text.encode()).hexdigest())

    def test_platform_hash_command_prints_the_hash(self) -> None:
        pinned = self.pin6()
        path = self.repo.root / "distribution.yaml"
        path.write_text(d.dump(pinned))
        out = io.StringIO()
        with mock.patch.object(d, "ROOT", self.repo.root), contextlib.redirect_stdout(out):
            self.assertEqual(d.main(["--file", str(path), "platform-hash"]), 0)
        self.assertEqual(out.getvalue().strip(), d.platform_hash(pinned, self.repo.root, 5))


PEBBLE = f"ghcr.io/letsencrypt/pebble:2.8.0@sha256:{'8' * 64}"
DNS_STAND_IN = f"ghcr.io/letsencrypt/pebble-challtestsrv:2.8.0@sha256:{'6' * 64}"
# Phase 9's test additions (compose/overlays/domains.yaml's form): Pebble and the DNS stand-in.
P9_DOMAINS = f"""\
x-kn-phase: 9
services:
  kn:
    environment:
      KN_EDGE_TLS_PORT: "8443"
  pebble:
    image: {PEBBLE}
  dns-stand-in:
    image: {DNS_STAND_IN}
"""
BILLING_NEXT = "b2" * 20


class Phase9PinTest(Base):
    """Spec p9/14 R4, C4: `pin --phase 9` takes Phase 6's modules, kn-billing's tag and the Phase 9
    infrastructure from the overlays; the phase-5 platform hash ignores every addition."""

    def setUp(self) -> None:
        super().setUp()
        self.repo.add({"compose/overlays/p6.gate.yaml": P6_GATE, "compose/overlays/domains.yaml": P9_DOMAINS})
        for repo, tag, commit in (
            ("kelta-io/kn-alerting", "v0.2.0", ALERTING),
            ("kelta-io/kn-alerting", "v0.1.0", ALERTING_PREVIOUS),
            ("kelta-io/kn-support", "v0.3.0", SUPPORT),
            ("kelta-io/kn-billing", "v0.3.0", BILLING_NEXT),
        ):
            self.sources.tags[(repo, tag)] = commit
            self.sources.images[(f"ghcr.io/{repo}", commit)] = digest_of(repo, commit)

    def pin(self, phase: int, modules: dict[str, str] | None = None) -> dict:
        return d.pin(self.data, self.sources, self.repo.root, phase=phase, modules=modules, log=lambda _: None)

    def test_pin_phase_9_takes_pebble_and_the_stand_in_from_the_overlays(self) -> None:
        pinned = self.pin(9, P6_TAGS)
        self.assertEqual((pinned["phase"], pinned["name"]), (9, "phase-9"))
        self.assertEqual(pinned["infrastructure"]["pebble"], PEBBLE)
        self.assertEqual(pinned["infrastructure"]["dns-stand-in"], DNS_STAND_IN)
        self.assertEqual(pinned["infrastructure"]["minio"], MINIO)
        self.assertEqual(sorted(pinned["modules"]), ["kn-alerting", "kn-alerting-previous", "kn-billing", "kn-support"])
        self.assertEqual(d.check(pinned, self.sources, self.repo.root, log=lambda _: None), [])
        # Phases 6 to 8 read neither.
        for phase in (6, 8):
            self.assertNotIn("pebble", self.pin(phase, P6_TAGS)["infrastructure"])
            self.assertNotIn("dns-stand-in", self.pin(phase, P6_TAGS)["infrastructure"])

    def test_pin_phase_9_takes_kn_billings_tag(self) -> None:
        pinned = self.pin(9, dict(P6_TAGS, **{"kn-billing": "v0.3.0"}))
        self.assertEqual(pinned["modules"]["kn-billing"], {
            "repo": "kelta-io/kn-billing", "tag": "v0.3.0", "commit": BILLING_NEXT,
            "digest": digest_of("kelta-io/kn-billing", BILLING_NEXT),
        })
        # Without --module it keeps the current file's tag.
        self.assertEqual(self.pin(9, P6_TAGS)["modules"]["kn-billing"]["tag"], "v0.2.1")
        with self.assertRaisesRegex(d.Problem, "kelta-io/kn-billing has no tag v9.9.9"):
            self.pin(9, dict(P6_TAGS, **{"kn-billing": "v9.9.9"}))

    def test_pin_phase_9_without_a_phase_6_modules_tag_is_refused(self) -> None:
        for missing in P6_TAGS:
            with self.subTest(module=missing):
                tags = {k: v for k, v in P6_TAGS.items() if k != missing}
                with self.assertRaisesRegex(d.Problem, f"modules.{missing}: the stacks run it and no tag is known"):
                    self.pin(9, tags)

    def test_platform_hash_phase_5_ignores_phase_9_additions(self) -> None:
        phase_5 = self.pin(5)
        root = self.repo.root
        base = d.platform_hash(phase_5, root, 5)
        phase_9 = self.pin(9, P6_TAGS)
        self.assertEqual(d.platform_hash(phase_9, root, 5), base, "Phase 6's modules, Pebble, the stand-in and the phase leave it alone")
        self.assertNotEqual(d.platform_hash(phase_9, root, 9), base, "at phase 9 its additions count")
        self.assertNotEqual(d.platform_hash(phase_9, root, 9), d.platform_hash(phase_9, root, 6), "Pebble and the stand-in count at 9")
        # A kn-billing a Phase 5 stack runs is part of the platform: a new tag is a new platform.
        moved = self.pin(9, dict(P6_TAGS, **{"kn-billing": "v0.3.0"}))
        self.assertNotEqual(d.platform_hash(moved, root, 5), base)


def sha(text: str) -> str:
    return d.hashlib.sha256(text.encode()).hexdigest()


class CliFilesTest(Base):
    """Spec p5/19 C23: kn-cli's `files` pin each target's binary; check proves the image serves them."""

    VERSION = "0.1.0"

    def setUp(self) -> None:
        super().setUp()
        self.repo.add({"monorepo/affects.toml": AFFECTS + '[images.kn-cli]\ndockerfile = "kn-cli/Dockerfile"\n'})
        digest = self.sources.build("kn-cli", C["e"])
        self.image = f"ghcr.io/kelta-io/kn-cli@{digest}"
        self.serve({target: f"binary for {target}" for target in d.CLI_TARGETS})
        self.data["images"]["kn-cli"] = {
            "digest": digest, "builtFrom": C["e"],
            "files": {t: {"sha256": sha(f"binary for {t}"), "size": len(f"binary for {t}")} for t in d.CLI_TARGETS},
        }

    def serve(self, binaries: dict[str, str], manifest_override=None, sums_override=None, commit: str = C["e"]) -> None:
        root = d.CLI_ROOT
        tree: dict[str, d.ImageFile] = {}
        targets, sums = {}, []
        for target, content in binaries.items():
            path = f"releases/{self.VERSION}/kelta-{target}"
            tree[root + path] = d.ImageFile(sha(content), len(content))
            targets[target] = {"path": f"/cli/{path}", "sha256": (manifest_override or {}).get(target, sha(content)), "size": len(content)}
            sums.append(f"{(sums_override or {}).get(target, sha(content))}  kelta-{target}")
        manifest = json.dumps({"manifestVersion": 1, "version": self.VERSION, "commit": commit, "targets": targets})
        tree[root + "manifest.json"] = d.ImageFile(sha(manifest), len(manifest), manifest)
        text = "\n".join(sums) + "\n"
        tree[root + "SHA256SUMS"] = d.ImageFile(sha(text), len(text), text)
        self.sources.image_trees[self.image] = tree

    def entry(self) -> dict:
        return self.data["images"]["kn-cli"]

    def test_files_are_pinned_from_the_manifest(self) -> None:
        current = copy.deepcopy(self.data)
        del current["images"]["kn-cli"]["files"]
        pinned = d.pin(current, self.sources, self.repo.root, log=lambda _: None)
        self.assertEqual(pinned["images"]["kn-cli"], self.entry())
        self.assertEqual(d.yaml.safe_load(d.dump(pinned))["images"]["kn-cli"], self.entry())
        self.assertEqual(self.problems(), [])

    def test_check_fails_on_a_changed_binary(self) -> None:
        binaries = {t: f"binary for {t}" for t in d.CLI_TARGETS}
        binaries["linux-x64"] = "a rebuilt binary"
        self.serve(binaries, manifest_override={"linux-x64": sha("binary for linux-x64")}, sums_override={"linux-x64": sha("binary for linux-x64")})
        self.assertProblem("/cli/releases/0.1.0/kelta-linux-x64 is")

    def test_check_fails_when_the_manifest_or_sha256sums_differ_from_the_pin(self) -> None:
        self.serve({t: f"binary for {t}" for t in d.CLI_TARGETS}, sums_override={"darwin-arm64": "0" * 64})
        self.assertProblem("SHA256SUMS names kelta-darwin-arm64")
        self.entry()["files"]["linux-arm64"]["sha256"] = "1" * 64
        self.assertProblem("the manifest's linux-arm64")

    def test_a_missing_target_or_pin_fails(self) -> None:
        self.serve({t: f"binary for {t}" for t in d.CLI_TARGETS if t != "darwin-arm64"})
        self.assertTrue(any("targets are" in p for p in d.cli_files_problems(self.entry(), self.sources)))
        del self.entry()["files"]
        self.assertTrue(any("run pin" in p for p in d.cli_files_problems(self.entry(), self.sources)))

    def test_the_manifest_names_the_build_commit(self) -> None:
        self.serve({t: f"binary for {t}" for t in d.CLI_TARGETS}, commit=C["d"])
        self.assertProblem(f"names commit {C['d']}, the image was built from {C['e']}")


class PartsTest(unittest.TestCase):
    def test_load_file_takes_a_name_as_distribution_yml_passes_it(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "distribution.yaml"
            path.write_text("schema: 2\n")
            self.assertEqual(d.load_file(str(path)), {"schema": 2})

    def test_env_names_every_image_and_module(self) -> None:
        _, data = world()
        lines = d.env_lines(data)
        self.assertIn(f"export KN_IMAGE=ghcr.io/kelta-io/kn@{data['images']['kn']['digest']}", lines)
        self.assertIn(f"export KN_BILLING_IMAGE=ghcr.io/kelta-io/kn-billing@{DIGEST['h']}", lines)
        self.assertEqual(len(lines), 4)

    def test_env_get_and_stack_files_still_read_the_old_form(self) -> None:
        legacy = d.load_file(LEGACY_FILE)
        self.assertTrue(any(line.startswith("export KN_CORE_IMAGE=ghcr.io/kelta-io/kn-core@sha256:") for line in d.env_lines(legacy)))
        self.assertEqual(d.get(legacy, "phase"), legacy["phase"])
        self.assertFalse(d.is_current(legacy))

    def test_rebuilt_by_reads_the_affected_set(self) -> None:
        self.assertIsNone(d.rebuilt_by(["specs/ops/monorepo.md"], "kn-core", d.ROOT))
        self.assertIn("kn-core", d.rebuilt_by(["kn-core/crates/core-authz/src/lib.rs"], "kn-core", d.ROOT) or "")
        self.assertIn("root build input", d.rebuilt_by(["Cargo.lock"], "kn-shell", d.ROOT) or "")

    def test_rebuilt_by_rejects_a_shell_retag_after_a_setup_bundle_change(self) -> None:
        self.assertIn("kn-shell", d.rebuilt_by(
            ["kn-shell/mfe/setup/src/blocks/builder/Preview.tsx"], "kn-shell", d.ROOT,
        ) or "")

    def test_rebuilt_by_reads_the_lock_by_content_when_it_knows_the_commits(self) -> None:
        # Only kn-core's locked packages moved: an image with no Rust package keeps its digest.
        with mock.patch("affected.git_lock_changed", return_value=lambda crates: crates == ["core-authz"]):
            span = ("a" * 40, "b" * 40)
            self.assertIsNone(d.rebuilt_by(["Cargo.lock"], "kn-postgres-clock", d.ROOT, span))
            self.assertIn("kn-core", d.rebuilt_by(["Cargo.lock"], "kn-core", d.ROOT, span) or "")

    def test_image_names_are_affects_tomls(self) -> None:
        self.assertIn("kn-core", d.image_names(d.ROOT))
        self.assertIn("kn-cli", d.image_names(d.ROOT))

    def test_pin_phase_5_takes_kn_mcp_and_kn_observability_from_the_split_overlay(self) -> None:
        # Spec p5/23 C5: the split stack reads both image variables from phase 5, and both are
        # in-tree images (affects.toml), so a phase 5 pin keeps them as images, never modules.
        read = d.platform_service_names(d.ROOT, 5)
        for name in ("kn-mcp", "kn-observability"):
            self.assertIn(name, read)
            self.assertNotIn(name, d.platform_service_names(d.ROOT, 4))
            self.assertIn(name, d.image_names(d.ROOT))

    def test_cargo_deps_read_patches_and_skip_other_owners(self) -> None:
        text = BILLING_CARGO + '[patch.crates-io]\npingora = { git = "https://github.com/kelta-io/pingora", tag = "0.9.0-kn.4" }\nx = { git = "https://github.com/other/x", tag = "v1" }\n'
        deps = d.cargo_deps(text, "w")
        self.assertEqual(sorted({(x.repo, x.kind, x.ref) for x in deps}),
                         [("kelta-io/kn-sdk-rust", "tag", "v0.40.0"), ("kelta-io/pingora", "tag", "0.9.0-kn.4")])

    def test_an_annotated_tag_peels_to_its_commit(self) -> None:
        text = f"{C['a']}\trefs/tags/v1\n{C['b']}\trefs/tags/v1^{{}}\n"
        self.assertEqual(d.parse_ls_remote(text, "v1"), C["b"])
        self.assertEqual(d.parse_ls_remote(f"{C['a']}\trefs/tags/v2\n", "v2"), C["a"])


class LiveHistoryTest(unittest.TestCase):
    """LiveSources reads kn-dev's ancestry and changed paths from the checkout."""

    def test_ancestry_and_changes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def git(*args: str) -> str:
                env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.com",
                       "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.com"}
                return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True, env=env).stdout.strip()

            git("init", "-q")
            (root / "a.txt").write_text("1")
            git("add", ".")
            git("commit", "-qm", "one")
            first = git("rev-parse", "HEAD")
            (root / "kn-core").mkdir()
            (root / "kn-core" / "b.rs").write_text("2")
            git("add", ".")
            git("commit", "-qm", "two")
            second = git("rev-parse", "HEAD")
            live = d.LiveSources(root / "cache", root)
            self.assertTrue(live.is_ancestor(first, second))
            self.assertFalse(live.is_ancestor(second, first))
            self.assertEqual(live.changed(first, second), ["kn-core/b.rs"])


if __name__ == "__main__":
    unittest.main()
