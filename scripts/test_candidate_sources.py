"""Source-candidate failures use real Cargo SourceID shapes, without network access."""

import json
import unittest

import candidate_sources as c
import distribution as d
from test_distribution import FakeSources

A, B, C = "a" * 40, "b" * 40, "c" * 40
SDK = "kelta-io/kn-sdk-rust"


def source(commit=A, kind="rev", ref=None, transport="https://"):
    return f"git+{transport}github.com/{SDK}?{kind}={ref or commit}#{commit}"


def manifest(repo="kn-sdk-rust", commit=A):
    return f'[dependencies]\nx = {{git="https://github.com/kelta-io/{repo}", rev="{commit}"}}\n'


def lock(*sources):
    return "\n".join(f'[[package]]\nname="crate{i}"\nversion="1.0.0"\nsource="{s}"' for i, s in enumerate(sources))


def world():
    sources = FakeSources()
    sources.trees[("kelta-io/kn-core", B)] = {"Cargo.toml": manifest(), "Cargo.lock": lock(source())}
    sources.trees[(SDK, A)] = {"Cargo.toml": '[package]\nname="sdk"', "Cargo.lock": "version=4"}
    services = {"kn-core": {"repo": "kelta-io/kn-core", "commit": B}}
    return sources, services


class IdentityTest(unittest.TestCase):
    def test_all_crates_share_identity_without_a_crate_name_allowlist(self):
        identities = c.lock_identities(lock(*([source()] * 12)))
        self.assertEqual(len(identities), 1)
        metadata = json.dumps({"packages": [{"name": "renamed", "source": source()}, {"name": "local", "source": None}]})
        self.assertEqual(c.metadata_identities(metadata), identities)

    def test_same_commit_tag_rev_and_transports_are_distinct(self):
        identities = c.lock_identities(lock(source(), source(kind="tag", ref="v1"), source(transport="ssh://git@")))
        self.assertEqual(len(identities), 3)

    def test_malformed_or_duplicate_queries_do_not_disappear(self):
        for bad in (source().replace("#" + A, "#abc"), source().replace("#", "&tag=v1#"), source().replace("?rev=", "?other="), source().replace("https://github.com", "https://example.com/github.com")):
            with self.subTest(bad=bad), self.assertRaises(d.Problem):
                c.cargo_identity(bad)

    def test_npm_full_commit_excludes_the_subdirectory_suffix(self):
        dep = d.npm_deps(json.dumps({"dependencies": {"@kn/sdk": f"git+ssh://git@github.com/kelta-io/kn-sdk-web.git#{A}&path:/packages/sdk"}}), "shell")[0]
        self.assertEqual((dep.kind, dep.ref), ("rev", A))

    def test_metadata_must_use_the_exact_locked_source(self):
        metadata = lambda s: json.dumps({"packages": [{"name": "any-name", "source": s}]})
        self.assertEqual(c.metadata_problems(lock(source()), metadata(source())), [])
        for wrong in (source(C), source(kind="tag", ref="v1"), source(transport="ssh://git@")):
            with self.subTest(wrong=wrong):
                self.assertEqual(len(c.metadata_problems(lock(source()), metadata(wrong))), 2)


class GraphTest(unittest.TestCase):
    def test_recursive_exact_graph(self):
        sources, services = world()
        graph = c.inspect(services, sources)
        self.assertEqual(graph.problems, [])
        self.assertEqual(graph.libraries, {"kn-sdk-rust": {"repo": SDK, "commit": A}})
        self.assertEqual(d.discover(services, sources, source_candidate=True).libraries, graph.libraries)
        self.assertTrue(d.discover(services, sources).problems)  # released mode still requires tags

    def test_same_sha_tag_rev_mix_is_rejected(self):
        sources, services = world()
        sources.tags[(SDK, "v1")] = A
        sources.trees[("kelta-io/kn-core", B)]["Cargo.lock"] = lock(source(), source(kind="tag", ref="v1"))
        self.assertTrue(any("mixed Cargo SourceIDs" in p for p in c.inspect(services, sources).problems))

    def test_stale_locked_commit_is_rejected(self):
        sources, services = world()
        sources.trees[("kelta-io/kn-core", B)]["Cargo.lock"] = lock(source(C, ref=A))
        self.assertTrue(any("locks " + C in p for p in c.inspect(services, sources).problems))

    def test_mutable_and_short_revisions_are_rejected(self):
        for ref in ("main", "abc123"):
            sources, services = world()
            sources.trees[("kelta-io/kn-core", B)]["Cargo.toml"] = manifest(commit=ref)
            self.assertTrue(any("requires a full commit" in p for p in c.inspect(services, sources).problems))

    def test_missing_library_tree_and_missing_lock_fail(self):
        for repo, commit, path in ((SDK, A, "Cargo.toml"), ("kelta-io/kn-core", B, "Cargo.lock")):
            sources, services = world()
            del sources.trees[(repo, commit)][path]
            self.assertTrue(c.inspect(services, sources).problems)

    def test_declared_dependency_missing_from_lock_fails(self):
        sources, services = world()
        sources.trees[("kelta-io/kn-core", B)]["Cargo.lock"] = "version=4"
        self.assertTrue(any("absent from Cargo.lock" in p for p in c.inspect(services, sources).problems))

    def test_transport_mix_and_duplicate_renamed_crates(self):
        sources, services = world()
        tree = sources.trees[("kelta-io/kn-core", B)]
        tree["Cargo.lock"] = lock(source(), source(), source(transport="ssh://git@"))
        self.assertTrue(any("mixed Cargo SourceIDs" in p for p in c.inspect(services, sources).problems))

    def test_manifest_and_lock_transport_must_match(self):
        sources, services = world()
        sources.trees[("kelta-io/kn-core", B)]["Cargo.lock"] = lock(source(transport="ssh://git@"))
        self.assertTrue(any("lock URL differs" in p for p in c.inspect(services, sources).problems))

    def test_external_fork_tag_is_resolved_and_kept(self):
        sources, services = world()
        sources.tags[("kelta-io/pingora", "v1")] = C
        sources.trees[("kelta-io/pingora", C)] = {"Cargo.toml": '[package]\nname="fork"', "Cargo.lock": "version=4"}
        tree = sources.trees[("kelta-io/kn-core", B)]
        tree["Cargo.toml"] += f'fork = {{git="https://github.com/kelta-io/pingora", tag="v1"}}\n'
        tree["Cargo.lock"] = lock(source(), f"git+https://github.com/kelta-io/pingora?tag=v1#{C}")
        graph = c.inspect(services, sources)
        self.assertEqual(graph.problems, [])
        self.assertEqual(graph.libraries["pingora"], {"repo": "kelta-io/pingora", "commit": C, "tag": "v1"})

    def test_service_link_must_match_its_deployed_commit(self):
        sources, services = world()
        services["kn-sdk-rust"] = {"repo": SDK, "commit": C}
        self.assertTrue(any("expected " + C in p for p in c.inspect(services, sources).problems))


if __name__ == "__main__":
    unittest.main()
