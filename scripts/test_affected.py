"""T9 (spec ops/monorepo D7.1): the affected set on the real tree."""
from __future__ import annotations

import io
import json
import re
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import affected  # noqa: E402


def groups(res: affected.Result) -> set[str]:
    return {s["group"] for s in affected.shards(res)}


class AffectedTest(unittest.TestCase):
    def test_wire_id_register_rebuilds_shell_and_acceptance(self):
        res = affected.compute(["kn-protocol/ids.yaml"])
        self.assertIn("kn-shell", res.pnpm)
        self.assertIn("kn-shell", res.images)
        self.assertIn("acceptance", res.jobs)

    def test_setup_bundle_changes_test_and_rebuild_the_shell(self):
        for path in ("kn-shell/mfe/setup/src/blocks/builder/Preview.tsx",
                     "kn-shell/mfe/setup/vite.config.ts"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertIn("@kn/mfe-setup", res.pnpm)
                self.assertIn("kn-shell", res.pnpm)
                self.assertEqual(set(res.images), {"kn-shell"})

    def test_docs_affect_nothing(self):
        res = affected.compute(["specs/ops/monorepo.md", "kn-core/docs/runbooks/jobs.md", "kn-core/CLAUDE.md"])
        self.assertFalse(res.everything)
        self.assertEqual(res.rust, set())
        self.assertEqual(res.pnpm, set())
        self.assertEqual(res.jobs, {"guards"})
        self.assertEqual(res.images, {})

    def test_migration_acceptance_only_builds_exact_target_archive(self):
        for path in ("acceptance/migration/fixture.mjs", ".github/workflows/migration-acceptance.yml",
                     ".github/scripts/migration-target-artifact.py", "scripts/test_migration_target_artifact.py"):
            with self.subTest(path=path):
                out = affected.outputs(affected.compute([path]))
                self.assertEqual(out["job_migration"], "true")
                self.assertEqual(out["rust_tests"], "false")
                self.assertEqual(out["rust_build"], "true")
                self.assertEqual(out["rust_build_packages"], "-p kn-core")
                self.assertEqual(json.loads(out["rust_archive_groups"]),
                                 [{"group": "core", "filter": "package(kn-core)"}])

    def test_other_acceptance_changes_do_not_compile_core(self):
        out = affected.outputs(affected.compute(["acceptance/gate/verdict.mjs"]))
        self.assertEqual(out["job_acceptance"], "true")
        self.assertEqual(out["job_migration"], "false")
        self.assertEqual(out["rust_build"], "false")

    def test_only_migration_files_run_the_migration_rehearsals(self):
        for path in ("kn-core/crates/kn-migrate-from-kelta/src/lib.rs", "kn-core/crates/core-tenancy/src/migration/identity.rs",
                     "kn-core/crates/kn-core/src/authz_it/data_import.rs", "scripts/test-db.sh"):
            with self.subTest(path=path):
                self.assertIn("migration", affected.compute([path]).jobs)
        # Neither another change to kn-core or its dependencies nor a root build input: the nightly has those.
        for path in ("kn-core/crates/kn-core/src/documents.rs", "kn-sdk-rust/crates/kn-db/src/lib.rs",
                     "kn-sdk-rust/crates/kn-config/src/lib.rs", "Cargo.toml", "Cargo.lock", ".github/workflows/ci.yml",
                     ".github/workflows/acceptance.yml", "monorepo/affects.toml"):
            with self.subTest(path=path):
                self.assertNotIn("migration", affected.compute([path]).jobs)
        self.assertIn("acceptance", affected.compute([".github/workflows/acceptance.yml"]).jobs)

    def test_migration_needs_archive_even_when_all_core_shards_passed(self):
        res = affected.compute(["kn-core/crates/kn-core/src/tenancy/it.rs"])
        with mock.patch.object(affected, "input_keys", side_effect=lambda units, *_: {key: "passed" for key in units}):
            with redirect_stderr(io.StringIO()):
                out = affected.outputs(res, passed={"passed"})
        self.assertEqual(out["rust_tests"], "false")
        self.assertEqual(out["rust_build_packages"], "-p kn-core")
        self.assertEqual(json.loads(out["rust_archive_groups"]),
                         [{"group": "core", "filter": "package(kn-core)"}])

    def test_kn_db_affects_every_rust_group(self):
        res = affected.compute(["kn-sdk-rust/crates/kn-db/src/lib.rs"])
        self.assertFalse(res.everything)
        # Every group but ui-core: the UI core is pure and never reaches kn-db (spec p2/46 R2).
        self.assertEqual(groups(res), {"sdk", "core", "identity", "edge", "notify", "observability", "mcp", "files", "kn"})
        self.assertIn("sdk", res.jobs)
        self.assertEqual(res.pnpm, set())

    def test_a_leaf_crate_affects_its_dependents_only(self):
        res = affected.compute(["kn-edge/crates/kn-edge/src/lib.rs"])
        self.assertIn("kn-edge", res.rust)
        self.assertIn("kn", res.rust)
        self.assertNotIn("kn-core", res.rust)
        self.assertEqual(groups(res), {"edge", "kn"})
        self.assertIn("kn-edge", res.images)
        self.assertIn("kn", res.images)
        self.assertEqual(res.kept.get("kn-core"), "no input changed")

    def test_a_symlinked_protocol_file_affects_its_readers(self):
        res = affected.compute(["kn-protocol/schemas/config/types/settings.json"])
        self.assertIn("protocol", res.jobs)
        self.assertIn("@kn/sdk", res.pnpm)
        self.assertIn("kn-shell", res.pnpm)
        self.assertIn("kn-shell", res.images)

    def test_system_metadata_affects_kn_protocol(self):
        # Kn-dev spec p8/04 R10: a system collection's `agent` feeds kn-protocol's agent surface.
        res = affected.compute(["kn-core/metadata/system/collections/flows.json"])
        self.assertFalse(res.everything)
        self.assertIn("protocol", res.jobs)
        self.assertIn("core-model", res.rust)
        self.assertIn("kn-core", res.rust)
        self.assertIn("core", groups(res))

    def test_tree_operations_affect_the_edge_and_core(self):
        # Kn-dev spec p9/04 R10: the edge and core embed the tree table through their own links.
        res = affected.compute(["kn-protocol/generated/tree-operations.json"])
        self.assertFalse(res.everything)
        self.assertIn("protocol", res.jobs)
        for crate in ("kn-routes", "kn-edge-core", "kn-edge", "core-authz", "kn-core"):
            self.assertIn(crate, res.rust)
        self.assertIn("edge", groups(res))
        self.assertIn("core", groups(res))

    def test_core_routes_affect_the_tree_check(self):
        # Kn-dev spec p9/04 R7: kn-protocol's check:tree reads core's routes file.
        res = affected.compute(["kn-core/metadata/system/routes.json"])
        self.assertIn("protocol", res.jobs)

    def test_a_root_file_affects_everything(self):
        for path in ("Cargo.lock", "rust-toolchain.toml", ".github/workflows/ci.yml", "pnpm-lock.yaml"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertTrue(res.everything)
                self.assertEqual(groups(res), {"sdk", "core", "identity", "edge", "notify", "observability", "mcp", "files", "ui-core", "kn"})
                self.assertTrue(res.pnpm)
                self.assertEqual(res.kept, {})

    def test_apple_runs_only_on_the_root_inputs_it_reads(self):
        # [scoped.apple]: the macOS job builds kn-ui-core-ffi with the pinned toolchain and reads
        # no pnpm input, nextest or cargo-deny config, or the affected-set map.
        for path in ("pnpm-lock.yaml", "package.json", "biome.json", ".node-version", "deny.toml", ".config/nextest.toml",
                     "scripts/affected.py", "monorepo/affects.toml", "monorepo/symlinks.txt"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertTrue(res.everything)
                self.assertNotIn("apple", res.jobs)
                self.assertTrue({"protocol", "acceptance", "tooling", "ui-core-wasm"} <= res.jobs)
        for path in ("Cargo.toml", "rust-toolchain.toml", ".cargo/config.toml", ".github/workflows/ci.yml", ".github/actions/pass-marker/action.yml"):
            with self.subTest(path=path):
                self.assertIn("apple", affected.compute([path]).jobs)
        # Another action is not the one it uses.
        self.assertNotIn("apple", affected.compute([".github/actions/rust-setup/action.yml"]).jobs)
        # An unmapped root path still runs every job.
        self.assertIn("apple", affected.compute(["a-new-root-file.txt"]).jobs)

    def test_apple_uses_only_the_actions_it_reads(self):
        _, job = affected.workflow_part((affected.ROOT / ".github/workflows/ci.yml").read_text(), "apple")
        reads = affected.load()[0]["scoped"]["apple"]["reads"]
        used = re.findall(r"uses: \./(\S+)", job)
        self.assertTrue(used)
        for action in used:
            self.assertTrue(affected.matches(f"{action}/action.yml", reads), action)

    def test_a_shared_file_runs_apple_only_when_its_part_moved(self):
        for path in ("Cargo.toml", ".github/workflows/ci.yml"):
            with self.subTest(path=path):
                res = affected.compute([path], part_changed=lambda *_: False)
                self.assertTrue(res.everything)
                self.assertNotIn("apple", res.jobs)
                self.assertTrue({"protocol", "acceptance", "ui-core-wasm"} <= res.jobs)
                self.assertIn("apple", affected.compute([path], part_changed=lambda *_: True).jobs)
        # Its own code still runs it.
        res = affected.compute(["Cargo.toml", "kn-ui-core/crates/kn-ui-core/src/lib.rs"], part_changed=lambda *_: False)
        self.assertIn("apple", res.jobs)

    def test_the_part_of_the_workflow_a_job_reads(self):
        text = (affected.ROOT / ".github/workflows/ci.yml").read_text()
        base = affected.workflow_part(text, "apple")
        self.assertIn("runs-on: [self-hosted, macOS, ARM64, kelta-macos]", base[1])
        self.assertIn("SQLX_OFFLINE", base[0])
        self.assertNotIn("ubuntu", base[1])
        # The block ends where the next job starts: every step is in it, no other job is.
        self.assertEqual(len(re.findall(r"^  \S", base[1], re.M)), 1)
        self.assertIn("pass-marker", base[1])
        same = text.replace("  quality-gate:", "  another-job:\n    runs-on: x\n\n  quality-gate:").replace(
            "    # The apple renderer", "    # Reworded")
        self.assertNotEqual(same, text)
        self.assertEqual(affected.workflow_part(same, "apple"), base)
        for old, new in (("run: swift test", "run: swift test -q"), ('SQLX_OFFLINE: "true"', 'SQLX_OFFLINE: "false"')):
            self.assertIn(old, text)
            self.assertNotEqual(affected.workflow_part(text.replace(old, new), "apple"), base)
        with self.assertRaises(KeyError):
            affected.workflow_part(text, "no-such-job")

    def test_the_part_of_cargo_toml_a_release_build_reads(self):
        text = (affected.ROOT / "Cargo.toml").read_text()
        keys = affected.dependency_keys(["kn-ui-core-ffi"], affected.rust_packages(affected.ROOT))
        self.assertTrue({"uniffi", "serde_json", "kn-ui-core"} <= keys)
        self.assertNotIn("axum", keys)
        base = affected.cargo_part(text, keys)
        self.assertIn("serde_json", base["workspace"]["dependencies"])

        def part(old: str, new: str) -> dict:
            self.assertIn(old, text)
            return affected.cargo_part(text.replace(old, new, 1), keys)

        self.assertEqual(part("[profile.dev]\n", "[profile.dev]\nopt-level = 2\n"), base)
        self.assertEqual(part("[workspace.dependencies]\n", '[workspace.dependencies]\nno-such-dep = "1"\n'), base)
        self.assertNotEqual(affected.cargo_part(text + "\n[profile.release]\nopt-level = 1\n", keys), base)
        line = next(ln for ln in text.splitlines() if ln.startswith("serde_json = "))
        self.assertNotEqual(part(line, 'serde_json = "0.1"'), base)

    def test_git_part_changed_fails_safe(self):
        same = affected.git_part_changed("HEAD", "HEAD")
        self.assertFalse(same("Cargo.toml", "apple", ["kn-ui-core-ffi"]))
        self.assertFalse(same(".github/workflows/ci.yml", "apple", []))
        self.assertTrue(same(".github/workflows/ci.yml", "no-such-job", []))
        self.assertTrue(same("Cargo.toml", "apple", ["no-such-crate"]))
        self.assertTrue(same("deny.toml", "apple", []))
        self.assertTrue(affected.git_part_changed("0" * 40, "HEAD")("Cargo.toml", "apple", ["kn-ui-core-ffi"]))

    def test_cargo_lock_runs_only_the_crates_whose_locked_packages_moved(self):
        # A dependency bump of kn-edge: kn-edge and its dependents, nothing else.
        res = affected.compute(["Cargo.lock"], lock_changed=lambda crates: crates == ["kn-edge"])
        self.assertFalse(res.everything)
        self.assertEqual(groups(res), {"edge", "kn"})
        self.assertNotIn("kn-core", res.rust)
        self.assertEqual(res.pnpm, set())
        self.assertEqual(res.jobs, {"guards"})
        self.assertIn("kn-edge", res.images)
        self.assertIn("kn-core", res.kept)
        # The UI core's packages moved: its crates, the WASM job's package, and Apple.
        res = affected.compute(["Cargo.lock"], lock_changed=lambda crates: crates == ["kn-ui-core"])
        self.assertFalse(res.everything)
        self.assertTrue({"kn-ui-core", "kn-ui-core-ffi", "kn-ui-core-wasm"} <= res.rust)
        self.assertIn("apple", res.jobs)
        # Unknown (no base, --paths, a failure): everything, Apple too.
        res = affected.compute(["Cargo.lock"])
        self.assertTrue(res.everything)
        self.assertIn("apple", res.jobs)
        # A lock change that moves no crate is unexpected: everything.
        res = affected.compute(["Cargo.lock"], lock_changed=lambda _: False)
        self.assertTrue(res.everything)
        self.assertIn("apple", res.jobs)
        # Another root input still means everything (but Apple, which it does not reach).
        res = affected.compute(["Cargo.lock", "pnpm-lock.yaml"], lock_changed=lambda crates: crates == ["kn-edge"])
        self.assertTrue(res.everything)
        self.assertNotIn("apple", res.jobs)

    def test_git_lock_changed_compares_the_merge_base_and_head(self):
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(io.StringIO()):
            affected.main(["--base", "HEAD", "--head", "HEAD", "--paths", "Cargo.lock", "--json"])
        # --paths: no base to compare, everything.
        self.assertEqual(json.loads(out.getvalue())["everything"], "true")
        same = affected.git_lock_changed("HEAD", "HEAD")
        self.assertIsNotNone(same)
        self.assertFalse(same(["kn-edge"]))
        self.assertTrue(same(["no-such-crate"]))
        self.assertIsNone(affected.git_lock_changed("0" * 40, "HEAD"))

    def test_a_crate_the_core_depends_on_runs_apple(self):
        # Through the Cargo graph: core-views -> kn-ui-core -> kn-ui-core-ffi.
        res = affected.compute(["kn-core/crates/core-views/src/definition.rs"])
        self.assertFalse(res.everything)
        self.assertIn("apple", res.jobs)
        self.assertNotIn("apple", affected.compute(["kn-edge/crates/kn-edge/src/lib.rs"]).jobs)

    def test_lock_closure(self):
        lock = """
version = 4

[[package]]
name = "root"
version = "0.1.0"
dependencies = ["a", "b 2.0.0"]

[[package]]
name = "a"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aa"

[[package]]
name = "b"
version = "1.0.0"

[[package]]
name = "b"
version = "2.0.0"
dependencies = ["a"]

[[package]]
name = "other"
version = "9.0.0"
"""
        got = affected.lock_closure(lock, ["root"])
        self.assertEqual([line.split()[0:2] for line in got], [["a", "1.0.0"], ["b", "2.0.0"], ["root", "0.1.0"]])
        # A package outside the closure moves nothing; one inside does.
        self.assertEqual(affected.lock_closure(lock.replace('"9.0.0"', '"9.1.0"'), ["root"]), got)
        self.assertNotEqual(affected.lock_closure(lock.replace('checksum = "aa"', 'checksum = "ab"'), ["root"]), got)
        self.assertNotEqual(affected.lock_closure(lock.replace('dependencies = ["a"]', 'dependencies = ["a", "other"]'), ["root"]), got)
        self.assertIsNone(affected.lock_closure(lock, ["missing"]))
        # The real lock resolves the core's crates.
        real = affected.lock_closure((affected.ROOT / "Cargo.lock").read_text(), ["kn-ui-core-ffi"])
        self.assertTrue(real and any(line.startswith("kn-ui-core ") for line in real))

    def test_a_module_manifest_runs_its_readers_only(self):
        # kn-core/modules links kn-protocol/modules: its readers run, not all of kn-core.
        res = affected.compute(["kn-protocol/modules/kn-mcp/kn-module.json"])
        self.assertFalse(res.everything)
        self.assertTrue({"core-modules", "core-settings", "core-vault", "kn-core"} <= res.rust)
        self.assertNotIn("core-views", res.rust)
        self.assertNotIn("apple", res.jobs)
        self.assertFalse(any("unmapped" in w for w in res.why))

    def test_every_reader_of_kn_core_modules_is_mapped(self):
        # A kn-core crate that names the link (`../modules/…`, `kn-core/modules`) must be in the
        # kn-core/modules/** rule, or a manifest change would skip its tests.
        cfg, rust, _, _ = affected.load()
        rule = next(r for r in cfg["path"] if "kn-core/modules/**" in r["glob"])
        pattern = re.compile(r"(?:\.\./)+modules[/\"]|kn-core/modules")
        readers = set()
        for path, _ in affected.tracked():
            if path.startswith("kn-core/crates/") and path.endswith((".rs", ".toml")):
                if pattern.search((affected.ROOT / path).read_text(errors="replace")):
                    readers.add(affected.owner(path, list(rust.values())).name)
        self.assertTrue(readers)
        self.assertLessEqual(readers, set(rule["rust"]))

    def test_an_unmapped_area_file_runs_the_whole_area(self):
        res = affected.compute(["kn-core/scripts/precheck.sh"])
        self.assertFalse(res.everything)
        self.assertIn("core-authz", res.rust)
        self.assertIn("core", groups(res))

    def test_the_rust_services_build_together_and_every_other_image_alone(self):
        def split(*paths):
            out = affected.outputs(affected.compute(list(paths)))
            return ([i["image"] for i in json.loads(out["images_services"])],
                    [i["image"] for i in json.loads(out["images_matrix"])["include"]])
        services = ["kn", "kn-core", "kn-edge", "kn-files", "kn-identity", "kn-mcp", "kn-notify", "kn-observability"]
        self.assertEqual(split("kn-edge/crates/kn-edge/src/main.rs"), (["kn", "kn-edge"], []))
        self.assertEqual(split("kn-shell/src/x.ts"), ([], ["kn-shell"]))
        # Every service is compiled in kn's Dockerfile.
        self.assertEqual(split("kn/Dockerfile")[0], services)
        everything = split("Cargo.toml")
        self.assertEqual(everything[0], services)
        self.assertIn("kn-conformance", everything[1])
        self.assertFalse(set(everything[0]) & set(everything[1]))
        # The compile names each of them: it selects the packages, and BINS the binaries.
        dockerfile = (affected.ROOT / "kn/Dockerfile").read_text()
        for name in services:
            self.assertRegex(dockerfile, rf"-p {name}[ \n]")

    def test_the_gate_runner_images_inputs_run_the_acceptance_jobs(self):
        # acceptance.yml builds acceptance/gate/Dockerfile, which copies these from outside acceptance/.
        res = affected.compute(["kn-identity/conformance/pins.env"])
        self.assertIn("acceptance", res.jobs)
        self.assertLessEqual({"asvs-map", "kn-identity", "kn-identity-admin", "kn-identity-conformance"}, res.rust)
        for path in ("scripts/oci_verify.py", "schemas/distribution.schema.json"):
            with self.subTest(path=path):
                self.assertTrue({"acceptance", "tooling"} <= affected.compute([path]).jobs)
        self.assertNotIn("acceptance", affected.compute(["scripts/affected_helper.sh"]).jobs)

    def test_the_wasm_guests_run_their_own_job(self):
        # The engine is its own workspace, outside the Cargo graph: only its job runs.
        for path in ("kn-sdk-rust/crates/kn-js-engine/src/lib.rs", "kn-sdk-rust/scripts/build-wasm-guests.sh"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertFalse(res.everything)
                self.assertEqual(res.jobs, {"guards", "wasm-guests"})
                self.assertEqual(res.rust, set())
        # kn-core's vendored copy: the job, and core-wasm, which embeds it.
        res = affected.compute(["kn-core/crates/core-wasm/engine/kn-js-engine.wasm"])
        self.assertIn("wasm-guests", res.jobs)
        self.assertIn("core-wasm", res.rust)

    def test_the_renderer_runs_its_own_job(self):
        # The renderer is its own workspace, outside the Cargo graph: only its job runs.
        for path in ("kn-core/crates/documents-render/src/compile.rs", "kn-core/scripts/build-renderer.sh"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertFalse(res.everything)
                self.assertEqual(res.jobs, {"guards", "renderer"})
                self.assertEqual(res.rust, set())
        # The formatter it is built with is a crate of the root workspace too (spec p8/45 R19).
        res = affected.compute(["kn-core/crates/kn-value-format/src/lib.rs"])
        self.assertIn("renderer", res.jobs)
        self.assertIn("kn-value-format", res.rust)
        # kn-core's vendored copy: the job, and core-documents, which embeds it.
        res = affected.compute(["kn-core/crates/core-documents/engine/kn-render.wasm"])
        self.assertIn("renderer", res.jobs)
        self.assertIn("core-documents", res.rust)
        # Its WIT.
        self.assertIn("renderer", affected.compute(["kn-protocol/wit/kn-render/render.wit"]).jobs)

    def test_a_kn_ui_core_change_runs_ui_core_ui_core_wasm_and_apple(self):
        # Spec p2/46 R7: the crate's shard, the WASM job and the macOS job.
        res = affected.compute(["kn-ui-core/crates/kn-ui-core/src/core.rs"])
        self.assertFalse(res.everything)
        self.assertTrue({"kn-ui-core", "kn-ui-core-wasm", "kn-ui-core-ffi"} <= res.rust)
        self.assertTrue({"ui-core-wasm", "apple"} <= res.jobs)
        self.assertIn("@kn/ui-core", affected.compute(["kn-sdk-web/packages/ui-core/src/driver.ts"]).pnpm)
        res = affected.compute(["kn-ui-core/scripts/build-wasm.sh"])
        self.assertIn("kn-ui-core-wasm", res.rust)
        self.assertIn("ui-core-wasm", res.jobs)

    def test_embedded_mcp_markdown_rebuilds_images_and_is_in_every_rust_context(self):
        root = affected.ROOT
        embedded = set()
        for source in (root / "kn-mcp/crates/kn-mcp/src").rglob("*.rs"):
            for name in re.findall(r'include_(?:str|bytes)!\(\s*"([^"\n]+\.md)"\s*\)', source.read_text()):
                path = (source.parent / name).resolve().relative_to(root)
                self.assertTrue((root / path).is_file(), path)
                embedded.add(path.as_posix())
        self.assertIn("kn-mcp/instructions-admin.md", embedded)
        self.assertIn("kn-mcp/instructions.md", embedded)
        cfg, *_ = affected.load(root)
        contexts = {image["dockerfile"] + ".dockerignore" for image in cfg["images"].values()
                    if image.get("service")}
        contexts.add("kn-core/crates/kn-migrate-from-kelta/Dockerfile.dockerignore")
        self.assertIn("kn/Dockerfile.dockerignore", contexts)
        self.assertIn("kn-mcp/Dockerfile.dockerignore", contexts)
        for path in sorted(embedded):
            with self.subTest(path=path):
                result = affected.compute([path])
                self.assertFalse(result.everything)
                self.assertTrue({"kn-mcp", "kn"} <= result.rust)
                self.assertTrue({"kn-mcp", "kn"} <= result.images.keys())
                for name in sorted(contexts):
                    with self.subTest(context=name):
                        # All these contexts exclude Markdown before the explicit embed includes.
                        lines = (root / name).read_text().splitlines()
                        after_markdown_exclusion = lines[lines.index("**/*.md") + 1:]
                        self.assertTrue(any(line.startswith("!") and affected.matches(path, [line[1:]])
                                            for line in after_markdown_exclusion), f"{name} omits {path}")

    def test_the_view_app_runs_kn_mcp_kn_and_its_job(self):
        # Spec p8/08 R21: the committed build is kn-mcp's input (and kn's), and the job compares it.
        res = affected.compute(["kn-sdk-web/packages/mcp-view/built/view.html"])
        self.assertFalse(res.everything)
        self.assertTrue({"kn-mcp", "kn"} <= res.rust)
        self.assertIn("@kn/mcp-view", res.pnpm)
        self.assertIn("mcp-view", res.jobs)
        res = affected.compute(["kn-protocol/ui/mcp-view/catalog.json"])
        self.assertTrue({"kn-mcp", "kn", "kn-ui-core"} <= res.rust)
        self.assertTrue({"protocol", "mcp-view"} <= res.jobs)
        # A block change reaches the view app through the pnpm graph (the job's filter).
        self.assertIn("@kn/mcp-view", affected.compute(["kn-sdk-web/packages/blocks/src/index.ts"]).pnpm)

    def test_a_core_views_change_runs_ui_core(self):
        res = affected.compute(["kn-core/crates/core-views/src/definition.rs"])
        self.assertTrue({"kn-ui-core", "kn-ui-core-wasm", "kn-ui-core-ffi"} <= res.rust)

    def test_a_render_fixture_change_runs_ui_core_wasm_and_apple(self):
        res = affected.compute(["kn-protocol/ui/conformance/render/actions/navigate.json"])
        self.assertFalse(res.everything)
        self.assertIn("kn-ui-core", res.rust)
        self.assertTrue({"protocol", "ui-core-wasm", "apple"} <= res.jobs)

    def test_the_apple_renderer_runs_its_own_job(self):
        # kn-apple is a Swift package and an Xcode project, outside both workspaces (spec p8/02 R61).
        for path in ("kn-apple/Sources/KeltaKit/Ports/HttpPort.swift", "kn-apple/Kelta.xcodeproj/project.pbxproj"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertFalse(res.everything)
                self.assertEqual(res.jobs, {"guards", "apple"})
                self.assertEqual(res.rust, set())
        # Its renderer manifests are R14's input too (spec ops/ui-portability R14, p8/02 W5), so the
        # portability check runs beside the macOS job.
        for path in ("kn-apple/catalog/renderer-apple.json", "kn-apple/catalog/renderer-watch.json"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertFalse(res.everything)
                self.assertEqual(res.jobs, {"guards", "apple", "protocol", "tooling"})
                self.assertEqual(res.rust, set())
        # Its prose runs nothing but Guards.
        self.assertEqual(affected.compute(["kn-apple/CLAUDE.md"]).jobs, {"guards"})
        # The UI contracts it reads, and the catalog's claims, run it too.
        for path in ("kn-protocol/ui/theme-scale-defaults.json", "kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json", "kn-shell/catalog/components.json"):
            with self.subTest(path=path):
                self.assertIn("apple", affected.compute([path]).jobs)
        # Another kn-protocol file does not.
        self.assertNotIn("apple", affected.compute(["kn-protocol/openapi/records.yaml"]).jobs)

    def test_the_clock_provider_runs_its_job_and_image(self):
        res = affected.compute(["clock-provider/kn_rate_clock.c"])
        self.assertEqual(res.jobs, {"guards", "clock"})
        self.assertEqual(set(res.images), {"kn-postgres-clock"})
        # Its smoke runs the role init script, which kn's compose test also reads.
        res = affected.compute(["compose/postgres/10-kelta-next.sh"])
        self.assertIn("clock", res.jobs)
        self.assertIn("kn", res.rust)
        self.assertNotIn("kn-postgres-clock", res.images)

    def test_a_failure_means_everything(self):
        out = io.StringIO()
        with mock.patch.object(affected, "compute", side_effect=[RuntimeError("boom"), affected.compute(["Cargo.lock"])]):
            with redirect_stdout(out), redirect_stderr(io.StringIO()):
                affected.main(["--paths", "kn-core/docs/x.md", "--json"])
        got = json.loads(out.getvalue())
        self.assertEqual(got["everything"], "true")

    def test_no_base_means_everything(self):
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(io.StringIO()):
            affected.main(["--base", "0" * 40, "--json"])
        self.assertEqual(json.loads(out.getvalue())["everything"], "true")

    def test_shards_partition_core_and_kn(self):
        res = affected.compute(["Cargo.lock"])
        names = [s["name"] for s in affected.shards(res)]
        self.assertIn("core 6/6", names)
        self.assertIn("kn 2/2", names)
        self.assertEqual(sum(1 for s in affected.shards(res) if s["fast_profile"]), 1)
        # Every core partition builds the template databases; no other group has any.
        self.assertEqual({s["group"] for s in affected.shards(res) if s["warm_filter"]}, {"core"})
        self.assertTrue(all(s["warm_filter"] for s in affected.shards(res) if s["group"] == "core"))

    def test_only_core_and_kn_take_large_runners(self):
        runners = {s["group"]: s["runner"] for s in affected.shards(affected.compute(["Cargo.lock"]))}
        self.assertEqual({g for g, r in runners.items() if r == "kelta-large"}, {"core", "kn"})
        self.assertEqual(set(runners.values()), {"kelta-large", "kelta-medium"})


class MarkerTest(unittest.TestCase):
    """D7.6: a unit's key moves with its inputs only, and a passed unit is skipped."""

    UNITS = {
        "edge": {"rust": ["kn-edge"], "def": "edge"},
        "cli": {"pnpm": ["kn-cli"], "def": "cli"},
        "apple": {"jobs": ["apple"], "lock": ["kn-ui-core-ffi"], "def": "apple"},
    }

    def keys_with(self, path: str | None) -> dict[str, str]:
        real = affected.tracked()
        edited = [(p, "0" * 40 if p == path else b) for p, b in real]
        with mock.patch.object(affected, "tracked", return_value=edited):
            return affected.input_keys(self.UNITS)

    def test_a_key_moves_with_its_inputs_only(self):
        base = self.keys_with(None)
        edge_src = next(p for p, _ in affected.tracked() if p.startswith("kn-edge/crates/kn-edge/src/"))
        self.assertNotEqual(self.keys_with(edge_src)["edge"], base["edge"])
        self.assertEqual(self.keys_with(edge_src)["cli"], base["cli"])
        cli_src = next(p for p, _ in affected.tracked() if p.startswith("kn-cli/src/"))
        self.assertEqual(self.keys_with(cli_src)["edge"], base["edge"])
        self.assertNotEqual(self.keys_with(cli_src)["cli"], base["cli"])
        # A root build input moves every key; a doc moves none.
        toolchain = self.keys_with("rust-toolchain.toml")
        self.assertNotEqual(toolchain["edge"], base["edge"])
        self.assertNotEqual(toolchain["cli"], base["cli"])
        self.assertEqual(self.keys_with("specs/ops/monorepo.md"), base)

    def test_cargo_lock_counts_as_each_units_locked_packages(self):
        base = self.keys_with(None)
        # The file alone moves nothing: only what it resolves for a unit's crates does.
        self.assertEqual(self.keys_with("Cargo.lock"), base)
        real = affected.lock_closure

        def moved_for_edge(lock, crates):
            got = real(lock, crates)
            return got + ["moved"] if "kn-edge" in crates else got

        with mock.patch.object(affected, "lock_closure", side_effect=moved_for_edge):
            keys = affected.input_keys(self.UNITS)
        self.assertNotEqual(keys["edge"], base["edge"])
        self.assertEqual(keys["cli"], base["cli"])
        self.assertEqual(keys["apple"], base["apple"])

    def test_the_apple_key_moves_with_what_it_reads_only(self):
        base = self.keys_with(None)["apple"]
        swift = next(p for p, _ in affected.tracked() if p.startswith("kn-apple/Sources/"))
        self.assertNotEqual(self.keys_with(swift)["apple"], base)
        self.assertNotEqual(self.keys_with("kn-ui-core/crates/kn-ui-core/Cargo.toml")["apple"], base)
        self.assertNotEqual(self.keys_with("rust-toolchain.toml")["apple"], base)
        for path in ("pnpm-lock.yaml", "monorepo/affects.toml", "kn-edge/crates/kn-edge/Cargo.toml"):
            with self.subTest(path=path):
                self.assertEqual(self.keys_with(path)["apple"], base)
        # Cargo.lock counts as the packages it resolves for the core, not as the file.
        self.assertEqual(self.keys_with("Cargo.lock")["apple"], base)
        with mock.patch.object(affected, "lock_closure", return_value=["kn-ui-core 9.9.9"]):
            self.assertNotEqual(affected.input_keys(self.UNITS)["apple"], base)

    def test_a_passed_apple_is_skipped(self):
        res = affected.compute(["kn-apple/Package.swift"])
        first = affected.outputs(res, set())
        self.assertEqual(first["job_apple"], "true")
        self.assertTrue(first["key_apple"])
        with redirect_stderr(io.StringIO()):
            again = affected.outputs(affected.compute(["kn-apple/Package.swift"]), {first["key_apple"]})
        self.assertEqual(again["job_apple"], "false")
        # Without markers (a local run) nothing is skipped.
        self.assertEqual(affected.outputs(res)["job_apple"], "true")

    def test_a_passed_unit_is_skipped(self):
        res = affected.compute(["kn-edge/crates/kn-edge/src/lib.rs"])
        first = affected.outputs(res, set())
        shard = json.loads(first["rust_matrix"])["include"][0]
        self.assertTrue(shard["key"])
        with redirect_stderr(io.StringIO()):
            again = affected.outputs(affected.compute(["kn-edge/crates/kn-edge/src/lib.rs"]), {shard["key"], first["key_rust_lint"]})
        names = [e["name"] for e in json.loads(again["rust_matrix"])["include"]]
        self.assertNotIn(shard["name"], names)
        self.assertEqual(again["run_rust_lint"], "false")
        if not names:
            self.assertEqual(again["rust_tests"], "false")


class CheckedPrBaseTest(unittest.TestCase):
    def test_checked_pr_merge_uses_its_actual_base(self):
        resolver = Path(__file__).resolve().with_name("ci-base.sh")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def git(*args: str) -> str:
                return subprocess.check_output(
                    ["git", "-C", directory, "-c", "user.name=CI fixture", "-c",
                     "user.email=fixture@example.test", *args],
                    text=True, stderr=subprocess.DEVNULL,
                ).strip()

            git("init", "-b", "main")
            (root / "README.md").write_text("base\n")
            git("add", ".")
            git("commit", "-m", "base")
            event_base = git("rev-parse", "HEAD")
            git("checkout", "-b", "doc-pr")
            (root / "specs").mkdir()
            (root / "specs" / "approved.md").write_text("approved design\n")
            git("add", ".")
            git("commit", "-m", "documentation")
            pr_head = git("rev-parse", "HEAD")
            git("checkout", "main")
            (root / ".github").mkdir()
            (root / ".github" / "workflow.txt").write_text("new root build input\n")
            git("add", ".")
            git("commit", "-m", "main advances")
            actual_base = git("rev-parse", "HEAD")
            git("merge", "--no-ff", "doc-pr", "-m", "synthetic PR merge")

            def resolve(base: str, head: str) -> str:
                return subprocess.check_output(
                    ["bash", str(resolver), base, head], cwd=root, text=True,
                ).strip()

            self.assertEqual(resolve(event_base, pr_head), actual_base)
            self.assertEqual(resolve(actual_base, pr_head), actual_base)
            changed = git("diff", "--name-only", resolve(event_base, pr_head), "HEAD").splitlines()
            self.assertEqual(changed, ["specs/approved.md"])
            self.assertFalse(affected.compute(changed).everything)
            # A normal push or mismatched checkout preserves the conservative event base.
            self.assertEqual(resolve(event_base, ""), event_base)
            self.assertEqual(resolve(event_base, actual_base), event_base)
            self.assertEqual(resolve("", pr_head), "")
            git("checkout", "doc-pr")
            self.assertEqual(resolve(event_base, pr_head), event_base)

if __name__ == "__main__":
    unittest.main()
