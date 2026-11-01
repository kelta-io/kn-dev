# OWASP ASVS (spec Q15, finding 10)

kn-identity is held to **OWASP ASVS 5.0.0 level 2** (levels 1 and 2) for the chapters of spec
p1/09a Q15: V1 (encoding of the pages), V2 (validation and anti-automation), V3 (cookies, CSP,
browser headers), V6 (authentication), V7 (sessions), V8 (authorization: the mint route),
V9 (self-contained tokens), V10 (OAuth and OIDC), V11 (cryptography), V13 (configuration and
secrets), V14 (data protection) and V16 (security logging). ASVS 4.0.3 has no OAuth/OIDC
chapter, so it is not used. The external ASVS L2 review stays the Phase 7 gate (ROADMAP).

## `docs/asvs.json`

- `standard`: the pinned source (release `v5.0.0_release`, commit `5cf9b03…`, the
  `…_en.flat.json` file and its SHA-256) and, copied from it, the chapter and section titles
  and every level 1 and 2 requirement id of those chapters, in release order: 205 ids. Never
  edit it by hand; regenerate it from the pinned file:

  ```sh
  gh release download v5.0.0_release --repo OWASP/ASVS -p '*_en.flat.json'
  jq --argjson c '["V1","V2","V3","V6","V7","V8","V9","V10","V11","V13","V14","V16"]' \
    '[.requirements[] | select((.chapter_id | IN($c[])) and (.L == "1" or .L == "2"))]
     | {chapters: (reduce .[] as $r ({}; .[$r.chapter_id] //= $r.chapter_name)),
        sections: (reduce .[] as $r ({}; .[$r.section_id] //= $r.section_name)),
        ids: map(.req_id)}' OWASP_Application_Security_Verification_Standard_5.0.0_en.flat.json
  ```

- `requirements`: one entry per id, in the same order, saying what holds it:
  - `tests`: tests of this workspace, as `<package>::<module path>::<fn>` (nextest's binary id and
    test name), such as `kn-identity::it::code_reuse_revokes_the_grant`;
  - `external`: tests or CI checks of another `kn-*` repo, as `<repo>: <name>` (`kn-acceptance`,
    `kn-core`, `kn-dev`, `kn-sdk-rust`);
  - `files`: in-repo documents or configuration (the documentation requirements, the lint and
    ban lists);
  - `planned`: what is missing and who delivers it (a slice or phase), or `Unscheduled: …` when no
    slice owns it yet: Craig decides those;
  - `notApplicable`: why the requirement cannot apply to kn-identity; it stands alone. Craig
    approves each reason;
  - `note`: optional context.

  An entry holds at least one of `tests`, `external`, `files` or `planned`, or `notApplicable`.

## The `asvs-map` check

The `asvs-map` crate (`crates/asvs-map`) has no code; its tests are the check, so
`ci / Quality Gate` runs it with the workspace (`cargo nextest run -p asvs-map`). It fails when:

- the chapters are not spec Q15's, a chapter's id count differs from the release's (a second
  copy in the test), an id is malformed, repeated, or has no section title;
- an id of the standard is not mapped, a mapped id is not in the standard, or the order differs;
- an entry holds nothing, an empty text, or `notApplicable` next to anything else, or an
  external name of an unknown repo;
- a named file does not exist;
- a named test does not exist in the workspace, or is `#[ignore]`d (CI's default run skips it).
  The check finds tests by parsing each crate's module tree from `src/lib.rs` (`syn`): a function
  with an attribute whose last segment is `test`.

A renamed or removed test therefore fails the check until the map follows. A new test that holds
a requirement joins its entry in the same PR; a slice that closes a `planned` entry replaces it
with its tests.

## Where it stands (09a build)

| | Count |
|---|---|
| Requirement ids | 205 (12 chapters, 58 sections) |
| Held by tests (116 in-repo, 127 distinct tests; 1 by kn-dev's CI SQL guard only) | 117 |
| Held by files only (documentation requirements, lints, ban list) | 20 |
| Planned only, nothing holds them yet | 40 |
| Not applicable | 28 |
| Entries with a `planned` part: slice 09b 16, slice 10 2, Phase 2 5, Phase 3 3, Phase 5 26, `Unscheduled` 12 | 64 |

The `Unscheduled` gaps: nosniff on JSON answers and redirects (V3.2.1, V3.4.4); a sign-in leaves
the browser's previous session valid until its TTL (V7.2.4); userinfo does not check `nbf`
(V9.2.1); 2048-bit RSA keys are accepted (V11.2.3); the shared `KN_INTERNAL_TOKEN` (V13.2.1);
no log inventory (V16.1.1, V16.2.3); failed sign-ins and lockouts write no `security` line, and
no test asserts `sign_in.succeeded` or `assertion.refused` (V16.3.1–V16.3.3); no test asserts
the WARN line of a core or KV failure (V16.3.4).

HSTS is the edge's (slice 10), and the entry (V3.4.1) says so.
