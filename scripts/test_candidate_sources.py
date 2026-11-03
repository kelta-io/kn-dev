"""Source-candidate failures use real Cargo SourceID shapes, without network access."""

import json
import unittest

import yaml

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
    def external_world(self, transitive=False):
        sources, services = world()
        fork = 'kelta-io/pingora'
        tag = '0.9.0-kn.4'
        identity = f'git+https://github.com/{fork}?tag={tag}#{C}'
        dep = f'[dependencies]\nproxy = {{git="https://github.com/{fork}", tag="{tag}"}}\n'
        sources.tags[(fork, tag)] = C
        sources.trees[(fork, C)] = {'Cargo.toml': manifest() if transitive else '[package]\nname="proxy"'}
        sources.trees[('kelta-io/kn-core', B)] = {'Cargo.toml': dep,
                                                         'Cargo.lock': lock(identity, source()) if transitive else lock(identity)}
        return sources, services, fork, identity, dep

    def test_external_library_without_development_lock_uses_exact_consumer_pin(self):
        sources, services, fork, _, _ = self.external_world()
        graph = c.inspect(services, sources)
        self.assertEqual(graph.problems, [])
        self.assertEqual(graph.libraries['pingora'], {'repo': fork, 'commit': C, 'tag': '0.9.0-kn.4'})

    def test_lockless_external_library_requires_actual_consuming_lock_entry(self):
        sources, services, _, _, _ = self.external_world()
        sources.trees[('kelta-io/kn-core', B)]['Cargo.lock'] = 'version=4'
        self.assertTrue(any('lacks a consuming Cargo.lock source pin' in p for p in c.inspect(services, sources).problems))

    def test_external_transitive_git_closure_must_be_in_every_consuming_lock(self):
        sources, services, _, identity, dep = self.external_world(transitive=True)
        self.assertEqual(c.inspect(services, sources).problems, [])
        edge = 'kelta-io/kn-edge'
        services['kn-edge'] = {'repo': edge, 'commit': 'd' * 40}
        sources.trees[(edge, 'd' * 40)] = {'Cargo.toml': dep, 'Cargo.lock': lock(identity)}
        self.assertTrue(any('absent from consuming Cargo.lock ' + edge in p for p in c.inspect(services, sources).problems))
        sources.trees[(edge, 'd' * 40)]['Cargo.lock'] = lock(identity, source())
        self.assertEqual(c.inspect(services, sources).problems, [])

    def test_external_present_lock_is_still_validated_and_service_lock_required(self):
        sources, services, fork, _, _ = self.external_world(transitive=True)
        sources.trees[(fork, C)]['Cargo.lock'] = lock(source(C, ref=A))
        self.assertTrue(any('locks ' + C in p for p in c.inspect(services, sources).problems))
        del sources.trees[(fork, C)]['Cargo.lock']
        sources.trees[(fork, C)]['Cargo.toml'] = '[package]\nname="proxy"'
        self.assertTrue(any('missing Cargo.lock' in p for p in c.inspect({'proxy': {'repo': fork, 'commit': C}}, sources).problems))

    def test_first_party_library_still_requires_its_own_lock(self):
        sources, services = world()
        del sources.trees[(SDK, A)]['Cargo.lock']
        self.assertTrue(any(SDK + '@' + A + ': missing Cargo.lock' in p for p in c.inspect(services, sources).problems))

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


class NpmLockTest(unittest.TestCase):
    def setUp(self):
        self.ref = f"git+ssh://git@github.com/kelta-io/kn-sdk-web.git#{A}&path:/packages/sdk"
        self.manifests = {"package.json": json.dumps({"dependencies": {"@kn/sdk": self.ref}})}
        self.lock = {
            "lockfileVersion": "9.0",
            "importers": {".": {"dependencies": {"@kn/sdk": {"specifier": self.ref, "version": self.ref + "(react@19.0.0)"}}}},
            "packages": {"@kn/sdk@" + self.ref: {"resolution": {"type": "git", "repo": "git@github.com:kelta-io/kn-sdk-web.git", "commit": A, "path": "/packages/sdk"}}},
        }

    def check(self):
        return c.npm_lock_problems(self.manifests, yaml.safe_dump(self.lock))

    def test_exact_subdirectory_and_peer_lock(self):
        self.assertEqual(self.check(), [])

    def test_stale_importer_version_is_rejected(self):
        self.lock["importers"]["."]["dependencies"]["@kn/sdk"]["version"] = self.ref.replace(A, B)
        self.assertTrue(any("version differs" in p for p in self.check()))

    def test_stale_package_resolution_is_rejected(self):
        next(iter(self.lock["packages"].values()))["resolution"]["commit"] = B
        self.assertTrue(any("unexpected Git package resolution" in p for p in self.check()))

    def test_stale_nested_peer_is_rejected(self):
        self.lock["snapshots"] = {"a": {"dependencies": {"nested": "package(" + self.ref.replace(A, B) + ")"}}}
        self.assertTrue(any("stale nested Git ref" in p for p in self.check()))

    def test_wrong_subdirectory_is_rejected(self):
        next(iter(self.lock["packages"].values()))["resolution"]["path"] = "/packages/ui"
        self.assertTrue(self.check())

    def test_missing_lock_and_missing_resolution_fail(self):
        self.assertTrue(c.npm_lock_problems(self.manifests, ""))
        self.lock["packages"] = {}
        self.assertTrue(any("missing Git package resolution" in p for p in self.check()))

    def test_undeclared_git_repo_in_lock_fails(self):
        extra = self.ref.replace("kn-sdk-web", "kn-unexpected")
        self.lock["packages"]["extra@" + extra] = {"resolution": {"type": "git", "repo": "git@github.com:kelta-io/kn-unexpected.git", "commit": A, "path": "/packages/sdk"}}
        self.assertTrue(any("unexpected Git package resolution" in p for p in self.check()))

    def test_removing_all_git_declarations_does_not_hide_stale_lock_sources(self):
        self.manifests = {"package.json": "{}"}
        self.assertTrue(any("unexpected Git package resolution" in p for p in self.check()))

    def test_workspace_importer_and_github_shorthand(self):
        self.manifests = {"packages/setup/package.json": json.dumps({"dependencies": {"@kn/sdk": f"github:kelta-io/kn-sdk-web#{A}&path:/packages/sdk"}})}
        self.lock["importers"] = {"packages/setup": self.lock["importers"]["."]}
        self.assertEqual(self.check(), [])


if __name__ == "__main__":
    unittest.main()
