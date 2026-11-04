# Candidate validation of existing upstream Git tags

Candidate consumers need to integrate with an upstream dependency after that upstream has
been released, while the consumer itself still has only a selected source commit and candidate
image. The source graph previously rejected first-party Cargo tags and assumed a pnpm
importer specifier had to equal its resolved commit. This prevented checking that release-order
graph before releasing its consumers.

Candidate validation now accepts either a full40 revision or an **existing exact Git tag**.
`Sources.peel` queries only `refs/tags/<declared>` and its annotated-tag peel; branch lookup,
version ranges and the consumer lock are never resolution authority. Missing tags, non-full
peels and a tag moved away from the locked/selected commit fail validation. A new validation
uses the current authoritative peel; no immutable-tag assumption or invented future tag is
accepted. No tag, release, dependency pin, application binary or published artifact is changed
by this tooling patch. The standing release hold and milestone requirements remain in force.

## Cargo identity

The tag peels to the same selected full source commit throughout the recursive closure.
Manifest declarations and every consuming lock must use one exact URL/ref-kind/ref identity;
a tag and a revision pointing at the same commit still fail when mixed. Tagged links to
services must equal the deployed service's selected source. First-party libraries and services
still require their own locks. The explicit lockless external-library exception still requires
each actual consuming lock and its full transitive Git closure.

Actual `cargo metadata --locked --all-features` must still equal each consumer's lock, including
renamed crates. The patch does not change candidate schema, main reachability/exact-source CI,
publisher evidence, OCI digest/source labels, installed Node proof, own source lock comparison,
registry verification or the legacy released validator.

## pnpm identity

The manifest's declaration and its importer `specifier` retain the same exact tag and
subdirectory. A tag must independently peel to a full SHA; it cannot borrow a convenient locked
commit. Importer `version`, package-key source, resolution `commit`/`path`, and every nested
peer/snapshot source must use that full SHA and a declared subdirectory. Only the first source
reference of the matching importer specifier may use its declared tag. A tag in a nested peer,
even inside that same specifier string, fails. Mixed tag/revision declarations still fail even
when both resolve to the same SHA; all SDK/UI/blocks references resolve to one SDK source.

## Evidence and limits

Focused regressions cover existing tags, missing/moved/short peels, branches/ranges, service
skew, own-lock requirements, same-SHA mixed Cargo SourceIDs, matching pnpm specifiers, all
three SDK subdirectories, wrong/stale resolved commits, tagged nested peers/package/snapshot
keys and wrong nested subdirectories.

The actual checked `distribution.yaml` Phase 1 graph was read from immutable Git objects and
live exact tag peels on 2026-11-03. Candidate recursive source inspection returned zero
problems. The retained [graph-only result](evidence/2026-11-03-p1-candidate-source-graph.json)
records its libraries and complete Cargo source identities. This check did not execute Cargo,
query registry images, verify source CI, build artifacts or run the deployed platform. It is
compatibility evidence for the graph validator, never a candidate or milestone verdict.
