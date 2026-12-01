"""T9 (spec ops/monorepo D7.1): the affected set on the real tree."""
from __future__ import annotations

import io
import json
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import affected  # noqa: E402


def groups(res: affected.Result) -> set[str]:
    return {s["group"] for s in affected.shards(res)}


class AffectedTest(unittest.TestCase):
    def test_docs_affect_nothing(self):
        res = affected.compute(["specs/ops/monorepo.md", "kn-core/docs/runbooks/jobs.md", "kn-core/CLAUDE.md"])
        self.assertFalse(res.everything)
        self.assertEqual(res.rust, set())
        self.assertEqual(res.pnpm, set())
        self.assertEqual(res.jobs, {"guards"})
        self.assertEqual(res.images, {})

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

    def test_a_root_file_affects_everything(self):
        for path in ("Cargo.lock", "rust-toolchain.toml", ".github/workflows/ci.yml", "pnpm-lock.yaml"):
            with self.subTest(path=path):
                res = affected.compute([path])
                self.assertTrue(res.everything)
                self.assertEqual(groups(res), {"sdk", "core", "identity", "edge", "notify", "observability", "mcp", "files", "ui-core", "kn"})
                self.assertTrue(res.pnpm)
                self.assertEqual(res.kept, {})

    def test_an_unmapped_area_file_runs_the_whole_area(self):
        res = affected.compute(["kn-core/scripts/precheck.sh"])
        self.assertFalse(res.everything)
        self.assertIn("core-authz", res.rust)
        self.assertIn("core", groups(res))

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
        self.assertIn("core 3/3", names)
        self.assertIn("kn 2/2", names)
        self.assertEqual(sum(1 for s in affected.shards(res) if s["fast_profile"]), 1)


class MarkerTest(unittest.TestCase):
    """D7.6: a unit's key moves with its inputs only, and a passed unit is skipped."""

    UNITS = {
        "edge": {"rust": ["kn-edge"], "def": "edge"},
        "cli": {"pnpm": ["kn-cli"], "def": "cli"},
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
        lock = self.keys_with("Cargo.lock")
        self.assertNotEqual(lock["edge"], base["edge"])
        self.assertNotEqual(lock["cli"], base["cli"])
        self.assertEqual(self.keys_with("specs/ops/monorepo.md"), base)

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


if __name__ == "__main__":
    unittest.main()
