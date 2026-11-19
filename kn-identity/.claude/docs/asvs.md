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
  - `tests`: tests of the crates under `kn-identity/crates/`, as `<package>::<module path>::<fn>`
    (nextest's binary id and test name), such as `kn-identity::it::code_reuse_revokes_the_grant`;
  - `external`: tests or CI checks outside kn-identity, as `<repo>: <name>` (`kn-core`,
    `kn-dev`, `kn-sdk-rust`: the names of the former repos, now kn-dev's directories and, for
    `kn-dev`, its root; the black-box suites are kn-dev's `acceptance/`);
  - `files`: documents or configuration, as paths from the kn-dev root (the documentation
    requirements, the lint and ban lists);
  - `planned`: what is missing and who delivers it (a slice or phase), or `Unscheduled: …` when no
    slice owns it yet: Craig decides those;
  - `notApplicable`: why the requirement cannot apply to kn-identity; it stands alone. Craig
    approves each reason;
  - `note`: optional context.

  An entry holds at least one of `tests`, `external`, `files` or `planned`, or `notApplicable`.

## The `asvs-map` check

The `asvs-map` crate (`crates/asvs-map`) has no code; its tests are the check, so CI's
`identity` shard runs it (`cargo nextest run -p asvs-map`, under `Quality Gate`). It fails when:

- the chapters are not spec Q15's, a chapter's id count differs from the release's (a second
  copy in the test), an id is malformed, repeated, or has no section title;
- an id of the standard is not mapped, a mapped id is not in the standard, or the order differs;
- an entry holds nothing, an empty text, or `notApplicable` next to anything else, or an
  external name of an unknown repo;
- a named file does not exist;
- a named test does not exist under `kn-identity/crates/`, or is `#[ignore]`d (CI's default run skips it).
  The check finds tests by parsing each crate's module tree from `src/lib.rs` (`syn`): a function
  with an attribute whose last segment is `test`.

A renamed or removed test therefore fails the check until the map follows. A new test that holds
a requirement joins its entry in the same PR; a slice that closes a `planned` entry replaces it
with its tests.

## Session lifetimes and their risk analysis (V7.1.1–V7.1.3, V7.3.1, V7.3.2, V10.4.8)

Spec p1/09b → Two lifetimes, P1 (Craig) and finding 19. Every sign-in has two lifetimes
(`sessions.md`, `refresh.md`):

| | Browser session (SSO at the issuer) | Grant (one client's refresh family) |
|---|---|---|
| Idle | `identity.session.idle-timeout-seconds`, 1800 s (30 min), read when the session is used | `identity.refresh.idle-timeout-seconds`, 2 592 000 s (30 days), per refresh token; each rotation starts a new window |
| Absolute | `identity.session.max-age-seconds`, 28 800 s (8 h) from the sign-in | `identity.refresh.max-age-seconds`, 7 776 000 s (90 days) from the sign-in; no refresh extends it |

- The values are platform settings with these seeded defaults
  (`package/platform/setting-definitions.json`). A tenant may only shorten them, for every user
  of the tenant, grant holders included: a tenant value above the platform's is refused, and
  readers take the smaller value (finding 19).
- **Risk analysis.** The browser session only spares the user the password form at the issuer,
  and a stolen session cookie could start grants for any client, so it is short. The grant is
  what keeps a user signed in to a client such as the SPA. Its defaults favor staying signed in:
  a user active at least once in 30 days stays signed in for up to 90 days. Today's Kelta has the
  same idle limit and no absolute limit. Compensating controls:
  - every refresh token works once, and a reused one revokes its whole grant (V10.4.5);
  - the SPA's refresh token lives only in an `HttpOnly`, `SameSite=Strict` cookie on the issuer's
    `/oauth2/` path, and the token endpoint checks `Origin` (09b C19);
  - a client with refresh tokens gets access tokens of at most 3600 s, and a revoked grant's
    access tokens get `KN_REVOCATIONS` markers that the edge refuses (09b C10);
  - end-session, a password change and a user's or tenant's status change end grants at once
    (V7.4.1–V7.4.3).
- **NIST SP 800-63B.** Phase 1 offers a password only (AAL1), and 800-63B asks for
  reauthentication at AAL1 at least every 30 days of an extended session. The 90-day absolute
  refresh limit exceeds that, on purpose: the product decision P1, the controls above, and the
  tenant setting. A tenant held to 800-63B sets `identity.refresh.max-age-seconds` to 2 592 000
  or less. MFA (AAL2) is Phase 5 (V6.3.3).
- **Concurrent sessions (V7.1.2).** No limit. Each sign-in in a browser makes one browser
  session (one `KN_IDENTITY_SESSIONS` entry) and each code redemption one grant. A user may hold
  any number of each, so no maximum is reached and nothing happens at one. The bucket's size
  (`kv.md`) bounds the total. End-session ends one browser's session and its grants; a password
  change or a status change ends all of the user's. A page that lists and ends them is Phase 2
  (V7.5.2, 09b P3).
- **Relying parties (V7.1.3, V7.6.1).** kn-identity is the only identity provider. A grant
  records the `sid` of the browser session it came from: ending that session (end-session)
  revokes the grant, while a session that idles out ends only SSO and its grants run to their
  own limits (09b Q1). A refreshed ID token keeps `sid` and `auth_time`. `prompt=login` and
  `max_age` force a new sign-in.

## Where it stands (09a and 09b builds)

| | Count |
|---|---|
| Requirement ids | 205 (12 chapters, 58 sections) |
| Held by tests (126 in-repo, 195 distinct tests; 1 by kn-dev's CI SQL guard only) | 127 |
| Held by files only (documentation requirements, lints, ban list) | 20 |
| Planned only, nothing holds them yet | 30 |
| Not applicable | 28 |
| Entries with a `planned` part: slice 10 2, slice 11 1, Phase 2 5, Phase 3 3, Phase 5 26, `Unscheduled` 12 | 49 |

Slice 09b closed its 13 planned entries: V6.2.2, V6.2.3, V6.4.1, V7.1.1–V7.1.3, V7.3.1,
V7.4.1, V7.4.3, V7.5.1, V7.6.1, V10.6.2 and V14.3.1, and added its tests to V7.3.2, V7.4.2,
V10.4.5 and V10.4.8. The sign-out confirmation (09b P4, C20) added its tests to V3.4.6,
V3.5.1, V7.4.1 and V10.6.2: without `id_token_hint`, end-session asks the user and ends only the
confirming browser's session. V14.3.1 keeps a slice 11 part: kn-shell clears what it keeps in the
browser. Spec 09b P3 defers three to Phase 2: an administrator ending a user's or everyone's
sessions (V7.4.5), a user listing and ending their sessions (V7.5.2), and a user revoking a
client's grants (V10.4.9). Each entry names what holds the ground meanwhile.

The `Unscheduled` gaps: nosniff on JSON answers and redirects (V3.2.1, V3.4.4); a sign-in leaves
the browser's previous session valid until its TTL (V7.2.4); userinfo does not check `nbf`
(V9.2.1); 2048-bit RSA keys are accepted (V11.2.3); the shared `KN_INTERNAL_TOKEN` (V13.2.1);
no log inventory (V16.1.1, V16.2.3); failed sign-ins and lockouts write no `security` line, and
no test asserts `sign_in.succeeded` or `assertion.refused` (V16.3.1–V16.3.3); no test asserts
the WARN line of a core or KV failure (V16.3.4).

Portal sign-in (kn-dev spec p5/10) closed V6.6.2 and V6.6.3 with `it::portal` tests, marked
V6.6.1 not applicable (no PSTN codes), and added tests to V6.3.1 and V7.2.4: a magic-link
redemption ends the browser's previous session, while a password sign-in still leaves it to its
TTL. The counts above are the 09a and 09b builds'.

HSTS is the edge's (slice 10), and the entry (V3.4.1) says so.
