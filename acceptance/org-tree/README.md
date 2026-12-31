# acceptance/org-tree/ — Kelta Next's org tree, black-box

Playwright `request` specs for Phase 9, the org tree inside a tenant
([`specs/p9/README.md`](../../specs/p9/README.md)). Kelta Next only. Every case is tagged with its
slice (`forSlice('p9/NN')`, [`support/slices.ts`](support/slices.ts)) and skips until the stack
under test has built it, so the Phase 1–8 gate lists ignore them (README → Definition of done).
Phase 9's gate list, `acceptance/gate/p9.yaml` (spec p9/14), names this suite: every file, with
`KN_PHASE=9` and every Phase 9 slice built.

**Status (2026-12-13, slices p9/01 to p9/06 built): with `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/06`, 133 cases pass and none fail** on a fresh local
all-in-one test stack with MinIO (`compose/minio.yaml`, kn-files' store configured), `ADMIN_TOKEN`
and the sign-in variables only: p9/01 16, p9/02 24, p9/03 26, p9/04 8, p9/05 31 and 28 of p9/06's
30 (186 skip: unbuilt slices, the cases that need `MEMBER_TOKEN`, tenant B, `PLATFORM_TOKEN` or
`OIDC_REFRESH_CLIENT_ID`, and p9/06's two kn-mcp cases, which need kn-mcp installed in tenant A).
p9/06's first runs found two faults in the suite and one in the server. The suite: the upload
link is in `data.meta.upload`, not the top-level `meta`; "a read of one's own node is not audited"
picked up the previous case's read, and now counts only events at A1. The server: a flow's record
tool below the root read a `root` collection, because the record entry's tool path skipped
`refused_off_root` (fixed in core-api).

**p9/14's run (2026-12-14): with `KN_PHASE=9` (`KN_SLICES` unset: every Phase 9 slice built) and
`KN_BILLING_URL`, 321 cases passed, 1 failed, 32 were skipped and 1 did not run** in the last full
run, on a local all-in-one test stack built from the branch (`compose.yaml`,
`compose/overlays/test.yaml`, `compose/overlays/p2.yaml`, `compose/minio.yaml`,
`compose/overlays/p4.test.yaml`, Keycloak, and kn-billing v0.5.0 with stripe-mock from the
`modules` profile), with the accounts, tenants and tokens of `acceptance/gate/fixtures.sh` run in
the gate runner, a fresh `ADMIN_TOKEN` per file, and tenant A's four domain quotas set to `null`. All
36 `@p9-14` cases pass (`gate-matrix` 12, `gate-escalation` 16, `gate-modules` 5, `gate-sessions` 3,
the last three times in a row), and `node-billing.spec.ts` passes 5 of 5 against kn-billing. The
failure was `audit.spec.ts`'s protected `audit.ancestor-reads` write, fixed in the suite during the
run (the file then passed 6 of 6). The 33 not run need the `domains` overlay (the DNS stand-in,
Pebble and the edge's TLS port: its images could not be pulled from ghcr.io) or depend on a case
that does. The runs found no fault in the server. They found eight in the suite: kn-mcp's `list_records` takes `page.size`; an approver must read the
collection and is not the submitter (06 R28), so the work case makes a root System Administrator one;
a user's tokens and the setting values take no `page[size]`; a node admin needs
`VIEW_SETUP` to reach a settings write before 07 R29 judges the key; the escalation snapshot now
leaves out use stamps (`lastUsedAt`), which a read moves; a delivery's previous node is at
`previous.references.orgNode`; R31's re-sign-in waits out the suspension's second (p9/02 R34
compares cutoffs in whole seconds and fails closed); and the claim retries kn-identity's
`503 Retry-After: 1`, which it answers for a moment after the gate tree's metadata is built.

**p9/12's run (2026-12-14): with `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/06,p9/07,p9/08,p9/10,p9/11,p9/12,p9/13`, 249 cases passed,
3 failed and 67 were skipped or not run** (the last full run; its `tagging.spec.ts` failure was
fixed after it and that file then passed alone, 8 of 8), on a local all-in-one test stack built from
the branch (`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`,
`compose/minio.yaml`), with tenants A, B and C, the accounts and tokens of
`acceptance/gate/fixtures.sh` (`KN_PHASE=2`, run in the gate runner): `ADMIN_TOKEN`, `MEMBER_TOKEN` (a
Standard User's access token), `TENANT_B_TOKEN`, `PLATFORM_TOKEN`, `ALLOW_MUTATION=1` and the sign-in
variables, and kn-files' store set by hand as fixtures step 11 does (its sweep schedule left at 15
minutes). All 23 `@p9-12` cases pass (`provisioning.spec.ts` 12, `offboarding.spec.ts` 11). The two
failures left are not this slice's: `audit.spec.ts › the tenant can turn ancestor-read audits off`
writes the protected `audit.ancestor-reads`, which needs the platform-admin grant this stack's
tenant admin does not hold, and `domains.spec.ts` (no domains overlay or its quota fixture). The
runs found three faults in the server, fixed in the slice: a template seed's `relationships` member
is reserved inside a JSON:API attribute value, so a template with a seed reference answered `500`
(now `references`, spec p9/12 D16); a lifecycle flow tool in a run bound below the root was refused
`ORG_NODE_NOT_ENFORCED`, since a step runs outside the tree gate (D18); and a history snapshot left
out `orgNode`, so the purge never erased a deleted record's versions (D19). They found seven in the
suite: a repeated `externalKey` is `400 unique` (D17), a root lookup read a list as one resource, a
waiting flow did not declare its signal, a reference in a `down` collection points at or below its
record (p9/03 R28), the export's settings rows are `setting-values` resources, an erased
attachment's object goes only once its upload link expires (the case now checks the row), and
`tagging.spec.ts` had not listed p9/12's three node-admin operations. The stack needed p9/11's
`kn_infra` grant to `kn_org_root` before bootstrap.

**p9/11's run (2026-12-14): with `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/06,p9/07,p9/08,p9/10,p9/11`, 206 cases passed, 3 failed and
110 were skipped or not run,** on a local all-in-one test stack with rate admission
(`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`), `ADMIN_TOKEN` (a fresh
one per spec file, also `PLATFORM_TOKEN`), `ALLOW_MUTATION=1`, a Standard User's PAT as
`MEMBER_TOKEN` and the sign-in variables; no tenant B. All 24 runnable `@p9-11` cases pass;
`node-billing.spec.ts` skips (no kn-billing). The three failures are not this slice's: the branding
case of `node-admin.spec.ts` (p9/10's run, below), `domains.spec.ts` (no domains overlay or its
quota fixture) and `files-mcp.spec.ts` (no kn-files store). The first run found one fault in the
suite: R17's case expected kn-edge's owner and category, and core owns `rate.node-share` (spec
p9/11 §10 D1). It found one in the stack: `kn-postgres-clock`'s init script grants `kn_infra` to
`kn_app` but not to `kn_org_root`, so `kn-bootstrap` refuses the database on the p2 overlay since
p9/03's role contract (R6); the run granted both by hand before bootstrap.

**p9/07's run (2026-12-13): with `KN_PHASE=9 KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/07`, 131 cases passed and none failed, twice in a row,** on a local all-in-one test stack with `ADMIN_TOKEN` (a fresh one per spec file) and the sign-in variables only (188 skip: unbuilt slices and the cases that need `MEMBER_TOKEN`, tenant B, `PLATFORM_TOKEN` or `OIDC_REFRESH_CLIENT_ID`). All 26 runnable `@p9-07` cases pass; the branding case waits for p9/08. The first run found one fault in the server, fixed in the slice: a node admin's update of a node out of reach was admitted and a write to a user outside its directory answered `USER_NOT_OWNED`, not `404` (spec p9/07 R10's note). It found four in the suite: a hidden-field sort is `403` (p2/24), a user's token list takes no `page[size]`, `surface.spec.ts` now opens the directory and the subtree to a node admin, and an assignment's unknown `orgNode` is `orgNodeNotInReach` once `org_assignment` is tree-scoped (p9/07 R15).

**p9/07's follow-up run (2026-12-13): with `KN_PHASE=9 KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/06,p9/07,p9/08`, 176 cases passed and 1 failed** (139 skipped) on a local all-in-one test stack without MinIO, with `ADMIN_TOKEN` (a fresh one per spec file) and the sign-in variables only. The failure is `files-mcp.spec.ts › attachments follow their record's reach`, which answers `424 FILES_STORE_UNAVAILABLE` because that stack had no file store; it is an environment gap, not a server fault. All 21 `node-admin.spec.ts` cases pass, including `brands its own node and below, marked keys only` (spec p9/07 R6, R28–R30). So do all 8 `branding.spec.ts` cases, including `an administrator bound at a node writes no value above it`, which replaces `… cannot write a node value`, and all 6 `node-invitations.spec.ts` cases.

p9/05's run: with `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05`, 105 cases passed and none failed, twice in a row, on a
local all-in-one test stack with `ADMIN_TOKEN` and the sign-in variables (`OIDC_*`,
`OIDC_SWITCH_*` the seeded `kelta-cli`) only: p9/01 16, p9/02 24, p9/03 26, p9/04 8 and all 31
of p9/05's (214 skip: unbuilt slices and the cases that need `MEMBER_TOKEN`, tenant B,
`PLATFORM_TOKEN` or `OIDC_REFRESH_CLIENT_ID`). p9/05's first run found four faults in the suite,
none in the server: `aggregateCount` read `total.count` (an `_aggregate`'s `total` is the
count); the list views' names had `_`, which `^[a-z][a-z0-9-]*$` refuses; the fixture's
collections had no display field, so a search hit's label was its id (it sets `displayFieldId`
now); and `/api/me/list-views` takes no `page[size]`. "A shared view of a root collection is not
served at a node" now asserts that such a view cannot be made (list views take user collections
only, p2/28), since no API path creates one; the `readThrough` drop is the unit test.

p9/04's run: with `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04`, 74 cases passed and none failed on a local all-in-one test stack
with `ADMIN_TOKEN` and the sign-in variables only (148 skip: unbuilt slices and the cases that need
`MEMBER_TOKEN`, tenant B, `PLATFORM_TOKEN` or `OIDC_REFRESH_CLIENT_ID`). All 8 of p9/04's cases
pass. The first of two runs failed one p9/02 case, `revocation.spec.ts` "a profile change applies
to the next request" (the picker did not show for `prompt=select_account`); the second run passed
it.

p9/03's run (p9/06's 30 cases written, not built then): with
`KN_PHASE=9 KN_SLICES=p9/01,p9/02,p9/03`, 73 cases passed and none failed, twice in a row, against a local
all-in-one test stack with tenant B and `PLATFORM_TOKEN`/`ALLOW_MUTATION=1` set: all 26 of p9/03's,
and p9/01's and p9/02's but the cases that need `MEMBER_TOKEN` and the third-party switch case
(`OIDC_REFRESH_CLIENT_ID`), which that run did not set. p9/03's first run found one fault in the
suite: `placement.spec.ts` "unique per node" set a field's `unique`, which `fields` does not have;
it sets `uniqueConstraint` now.

The earlier p9/02 run (2026-12-12): 43 cases passed and 8 skipped with `KN_PHASE=9 KN_SLICES=p9/01,p9/02` against a local all-in-one test stack (`compose.yaml`,
`compose/overlays/test.yaml`) on tenants above FREE (the default tier, PROFESSIONAL): p9/02's 25
of 27, p9/01's 18. The skips are the cases that need `MEMBER_TOKEN` or tenant B, which that run
did not set (slice p9/01's run passed its 24 with them). The first p9/01 run found one fault in
the suite: `moves.spec.ts` named its types with the tag `moveType`, which the type name's
pattern (`^[a-z][a-z0-9-]{0,62}$`, spec R1) refuses; it is `move-type` now. The first p9/02 runs
found five faults in the suite or its setup and three in the server, all fixed in its PR. In the suite: the
form reader did not decode `&#x2f;`; the claim password began `Acc-`, which kn-identity refuses
for an `acc-…` email; and the driver's form posts sent no `Origin`, which the picker requires.
Outside it: `platform/identity-refresh-client.sh` copied `firstParty: true`, and `I/mfa-factors`
needs `filter[user]`. In the server: R1's conflict had no `source.pointer`; R27's node
`nodeType` was a relationship; and R13 failed the sign-in instead of answering `access_denied`.

## Environment

[`support/org-tree.ts`](support/org-tree.ts) lists every variable. In short: `API_BASE_URL` and
`ADMIN_TOKEN` (tenant A's System Administrator) are required; `MEMBER_TOKEN` (a Standard User),
`TENANT_B_BASE_URL` with `TENANT_B_TOKEN`, and `PLATFORM_TOKEN` with `ALLOW_MUTATION=1` each open
more cases. `KN_PHASE` and `KN_SLICES` say what the stack has built (`KN_PHASE=9
KN_SLICES=p9/01,p9/02`).

The gate (slice p9/14) runs every file with every Phase 9 slice built and adds: `KN_BILLING_URL`
(kn-billing's own address, which `node-billing.spec.ts` installs through the module fixture) or
`KN_BILLING_INSTALLED=1`; `MODULE_FIXTURE_ORIGIN`, the origin the stack reaches the module fixture
at (default `https://module-fixture:8443`); and `QUIET_MS`, how long `gate-matrix.spec.ts`'s
realtime case listens for a message it must not get (default 5000).

Slice p9/02's sign-in and revocation cases also need tenant A's issuer and a public PKCE client
([`support/sign-in.ts`](support/sign-in.ts)): `OIDC_ISSUER`, `OIDC_CLIENT_ID` and
`OIDC_REDIRECT_URI` (optional `AUTH_BASE_URL`, as in `acceptance/identity/`). The switch is a
refresh (spec R19), so the switch cases need a first-party public client that answers refresh
tokens in the body: `OIDC_SWITCH_CLIENT_ID` and `OIDC_SWITCH_REDIRECT_URI`, the seeded CLI client
(`kelta-cli`) and its loopback callback. `OIDC_REFRESH_CLIENT_ID` with `OIDC_REFRESH_REDIRECT_URI`,
a client with refresh tokens that is not first-party (`acceptance/platform/identity-refresh-client.sh`
adds one, `firstParty: false`), opens the third-party switch case. For p9/02, `ADMIN_TOKEN` must be an OIDC access
token, not a PAT: the cases mint claim links (`POST <issuer>/claim-links`), which admit `amr`
`oidc` only. It must hold `MANAGE_USERS` (System Administrator does) and outlive the run (900 s by
default). The cases create users, set their passwords through claim links, and leave them
`INACTIVE`. The suite drives kn-identity's pages with its own small driver; it never imports
another suite's Playwright runtime.

Slice p9/03's cases sign one person in twice, bound at A and at A1 (`support/reach.ts`), with the
same `OIDC_*` client; `ADMIN_TOKEN` (a root binding) builds the tree, three collections and their
records, so it also needs `CUSTOMIZE_APPLICATION` (System Administrator holds it). Each file builds its
own fixture in `beforeAll` and removes it in `afterAll`. Run them with `KN_SLICES=p9/01,p9/02,p9/03`.

```bash
cd acceptance/org-tree && npm ci && KN_PHASE=9 KN_SLICES=p9/01,p9/02 npx playwright test
```

Slice p9/04's cases (built) run on p9/03's fixture (`support/reach.ts`) and need nothing new. The
sweep reads `kn-protocol/generated/tree-operations.json` from the checkout, so run the suite from a
kn-dev checkout at the commit under test, with `KN_SLICES=p9/01,p9/02,p9/03,p9/04`;
`switch.spec.ts`'s allow-list case then expects `/api/me/permissions` to pass (p9/04 §5 Q1).

Slice p9/05's cases (built) build their own fixture (`support/surfaces.ts`) on
p9/03's: the same `OIDC_*` client, and `ADMIN_TOKEN` creates three collections with a searchable,
tracked `name`, a record of each at every node, metrics and shared list views, and removes them.
The search cases wait for the indexer once in `beforeAll` (up to 60 s). `realtime.spec.ts` opens
sockets with Node's global `WebSocket`; its switch case needs `OIDC_SWITCH_*`, as p9/02's. Run
them with `KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05`; `surface.spec.ts`'s `_aggregate` case and
`tagging.spec.ts`'s open-set case then expect 05's operations open (p9/05 C7).

Slice p9/08's cases (built) need nothing new: `node-settings.spec.ts` runs on
`ADMIN_TOKEN` alone (plus `MEMBER_TOKEN` and tenant B for one case each), and `branding.spec.ts`
on the `OIDC_*` variables p9/02 uses. They write node values, `ui-themes` rows and `ui-messages`
rows of a per-run message set, and delete them before the nodes. Run them with `p9/08` in
`KN_SLICES` (`KN_SLICES=p9/01,p9/02,p9/08`). Its first run (2026-12-13), against a local all-in-one test stack with tenant B and
`PLATFORM_TOKEN` set and no `MEMBER_TOKEN`, passed 19 of its 20 cases (the member case skips),
and the suite passed 66 with none failing, twice in a row, with `KN_SLICES=p9/01,p9/02,p9/08`.
Before that run, the slice's kn-core DB tests had found two server faults, both fixed in its PR:
the preview route refused `?orgNodeId=`, and an export failed once any node value existed.

Slice p9/07's cases (built) need nothing new: `node-admin.spec.ts` and
`node-invitations.spec.ts` build their own fixture (`support/node-admin.ts`: p9/03's tree, three
profiles of the run and a node admin signed in bound at A) with the `OIDC_*` variables p9/02 uses.
`ADMIN_TOKEN` creates profiles and grants, so it needs `MANAGE_USERS` and `CUSTOMIZE_APPLICATION`
(System Administrator holds both). Two cases sign in one more person each (a member at A1; a
System Administrator bound at A with a member profile). The branding case of `node-admin.spec.ts`
(R28–R30) is tagged `p9/08` too: it runs once slice 08's node setting scope is built.

**p9/10's first runs (2026-12-13), without the `domains` overlay:** the machine's Docker could
not pull Pebble's images from ghcr.io, so the stack was `compose.yaml` with
`compose/overlays/test.yaml`, written with `KN_DOMAINS=1 scripts/stack-origin.sh`, with tenant B,
`PLATFORM_TOKEN`, `ALLOW_MUTATION=1` and a fresh `ADMIN_TOKEN` per spec file. With `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/07,p9/08,p9/10`, 170 cases passed, 1 failed and 148 were
skipped, twice in a row. All 12 runnable `@p9-10` cases pass; the 17 that need the DNS stand-in,
`EDGE_TLS_URL` or Pebble skip. The one failure is `node-admin.spec.ts › brands its own node and below`
(`@p9-07 @p9-08`): `/api/admin/setting-values` is `root-only` on main too, so a node admin's write at
its node waits for p9/07 R6. The first run found one fault in the server, fixed in the slice: a
missing `orgNode` answered the generic `nullable`, not R3's `required`. It found two in the suite:
the removal case needs the DNS stand-in (`DNS_ERROR`, not `RECORD_MISSING`, without it), and tenant
B's cross-tenant node is `orgNodeNotInReach` once p9/07 is built. The overlay's cases still need a
run on a machine that can pull Pebble.

Slice p9/10's cases (built) need the `domains` overlay
([`compose/overlays/domains.yaml`](../../compose/overlays/domains.yaml), `.claude/docs/stacks.md` →
Custom domains overlay): Pebble as the test ACME CA and `pebble-challtestsrv` as the DNS the platform
asks for proofs ([`support/domains.ts`](support/domains.ts)). Bring the stack up with it, write its
fixtures with `KN_DOMAINS=1 scripts/stack-origin.sh` (after first access), fetch Pebble's issuing
root, and run with `p9/10` in `KN_SLICES`, beside `API_BASE_URL`, `ADMIN_TOKEN` and the `OIDC_*`
variables (Environment, above):

```bash
docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/domains.yaml up --build --wait
KN_DOMAINS=1 ADMIN_PASSWORD=… scripts/stack-origin.sh
curl -sf --cacert compose/pebble/pebble-minica-root.test-only.pem https://localhost:15000/roots/0 >/tmp/pebble-root.pem
cd acceptance/org-tree && DNS_STAND_IN_URL=http://localhost:8055 EDGE_TLS_URL=https://localhost:8443 \
  CUSTOM_HOST_CA_FILE=/tmp/pebble-root.pem OIDC_SPA_CLIENT_ID=kelta-platform \
  KN_PHASE=9 KN_SLICES=p9/01,p9/02,p9/10 npx playwright test tests/domains.spec.ts tests/custom-hosts.spec.ts
```

- `DNS_STAND_IN_URL`: the DNS stand-in's management API (`/set-txt`, `/clear-txt`). Every case
  that activates a host needs it; without it only the add, validation and permission cases run.
- `EDGE_URL`: the edge's plain listener, which defaults to `API_BASE_URL`'s origin. The cases send
  a custom `Host` to it.
- `EDGE_TLS_URL`: the edge's TLS listener (`KN_EDGE_TLS_PORT`). With it, every custom-host request
  goes over TLS with the host as SNI, and the certificate and SNI cases run.
- `CUSTOM_HOST_CA_FILE`: Pebble's root, so the certificate case also checks the chain.
- `OIDC_SPA_CLIENT_ID`: the platform SPA's client id, for the callback, brand and preferred
  assignment cases, beside the `OIDC_*` variables p9/02 uses.
- `CERT_BOUND_MS` (120000): how long a case waits for a certificate.
- `CHECK_SPACING_MS` (11000): the wait between two checks of one domain, past the stack's
  `domains.check.min-interval-seconds`.

Tenant A must allow the suite's domains: `domains.spec.ts` checks in `beforeAll` that
`quota.max-custom-domains` and `quota.custom-domain-adds-per-day` leave room for 70 more (FREE
allows none, the tier above 20 adds a day), and fails at once with the reason. Raise both tenant
values for the run, or set them to `null`. The overlay's fixtures set `domains.takeover.confirm-seconds`
to a few seconds, so the takeover case confirms within its checks.

The test hosts are `<tag>-<run>.domains.example.test`, which resolve nowhere: the cases name the host
in `Host` and SNI and never look it up. Every case deletes its domains and clears its TXT records.
The quota case needs `PLATFORM_TOKEN` and `ALLOW_MUTATION=1`; the takeover case needs tenant B.
The overlay's fixtures set tenant A's own quota values to `null` and the takeover confirmation to
5 s.

Slice p9/09's cases (built; add `p9/09` to `KN_SLICES`) need the `domains` overlay's DNS stand-in for the
proof, as p9/10's do, and the Phase 5 test overlay's Keycloak for the federation cases
([`support/node-identity.ts`](support/node-identity.ts)):

- `DNS_STAND_IN_URL`: every case that makes an email domain `ACTIVE`; without it only the add,
  validation, permission and policy cases run.
- `KEYCLOAK_URL` (`https://localhost:8443`), `KEYCLOAK_ISSUER_ORIGIN` (`https://keycloak:8443`),
  `KEYCLOAK_ADMIN`, `KEYCLOAK_ADMIN_PASSWORD`: Keycloak as `acceptance/auth/` reaches it. Each
  federation case makes its own realm and deletes it; without the admin they skip.
- The `OIDC_*` variables p9/02 uses; the switch case also `OIDC_SWITCH_*`.

The email domains are `<tag>-<run>.mail.example.test` (RFC 2606, never mailed), proven through the
DNS stand-in. Tenant A must allow them: both files check in `beforeAll` that
`quota.max-email-domains` and `quota.email-domain-adds-per-day` leave room for 40 more (FREE allows
none, the tier above 20 adds a day, fewer than one run makes), and fail at once with the reason:
raise both tenant values for the run, or set them to `null`. The custom-host case also needs p9/10's
`quota.max-custom-domains` room. Every case deletes its email domains, node values, providers,
methods, credentials, realms and people.

**p9/09's first run (2026-12-14):** the stack was `compose.yaml` with `compose/overlays/test.yaml`,
`compose/overlays/p2.yaml` and Keycloak (`compose/keycloak.yaml`, with `kn` trusting the test CA
bundle), written with `KN_PHASE=5 KN_DOMAINS=1 scripts/stack-origin.sh`. It ran without the
`domains` overlay, because the machine's Docker could not pull Pebble's images from ghcr.io. Tenant
B, `PLATFORM_TOKEN`, `ALLOW_MUTATION=1`, a fresh `ADMIN_TOKEN` per spec file and tenant A's own
`quota.max-email-domains` and `quota.email-domain-adds-per-day` (set to `null`) were in place. With
`KN_PHASE=9 KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/06,p9/07,p9/08,p9/09,p9/10`, 212 cases passed,
3 failed and 104 were skipped or did not run. Two of the failures were faults in this slice's suite,
both now fixed, and `node-identity.spec.ts` then passed 7 of 7 runnable cases:
- **IN_USE:** a node's `IN_USE` names a provider and its method by natural key (p2/08 G2's
  `dependants`), not by id.
- **Picking a node that needs MFA** signs in again for that assignment, as p9/02 R33 does for a
  profile. The MFA step follows the password.

The third failure, `files-mcp.spec.ts`, is `424 FILES_STORE_UNAVAILABLE`: the stack had no file
store. `email-domains.spec.ts` passed 10 cases. 15 of p9/09's cases skip without
`DNS_STAND_IN_URL`; they still need a run on a machine that can pull the overlay's images. The p2
overlay's `kn-bootstrap` needed the `kn_infra` grants to `kn_org_root` by hand, as in p9/11's run.

Slice p9/06's cases run on p9/03's fixture (`support/reach.ts`) with
the same `OIDC_*` client. `ADMIN_TOKEN` also writes flows, scheduled jobs, an approval process and
a tenant setting value (`audit.ancestor-reads`, removed again), so it needs the setup
permissions that write them (System Administrator holds them). The person at A and A1 holds System Administrator,
which includes `BULK_RECORD_JOBS`. The kn-files cases skip on a stack that does not serve kn-files,
and the kn-mcp cases skip unless kn-mcp is installed in tenant A and slice p9/05 is built (spec A5). `RUN_WAIT_MS` (60000) bounds each
wait for a run, a job run or a bulk job. The kn-files cases need kn-files' store configured (a
platform credential `kn-files-store` and the `files.store.*` settings; `compose/minio.yaml` serves one).

Slice p9/11's cases (built) run on p9/03's fixture (`support/reach.ts`) with
the same `OIDC_*` client. `ADMIN_TOKEN` writes `node-quotas` rows (`CUSTOMIZE_APPLICATION`), node
`entitlementOverrides` (`MANAGE_ORG_TREE`) and node values of `rate.node-share`, and
deletes them. `node-usage.spec.ts` waits up to `USAGE_WAIT_MS` (60000) for the edge's usage report;
its permission case needs `MEMBER_TOKEN`. `node-rate-shares.spec.ts`'s admission case needs
`PLATFORM_TOKEN` and `ALLOW_MUTATION=1` (it gives tenant A a finite `quota.api-calls-per-day` and
puts it back), and a stack with rate admission installed (`compose/overlays/p2.yaml`: the clock
provider and `kn rate-admission install`): without it a finite budget answers `503
RATE_LIMIT_UNAVAILABLE` to every call of the tenant, the put-back included. `node-billing.spec.ts`
needs kn-billing, at the version with node plans, in tenant A (`support/billing-node.ts`, spec
p9/14 C17): with `KN_BILLING_URL` (kn-billing's own plain-HTTP address) the file starts the module
fixture, proxies `/kn-billing` to it, registers its manifest with `PLATFORM_TOKEN` and installs it
in tenant A with a fresh `stripe` credential unless kn-billing is already there, and removes what
it installed in `afterAll`; with `KN_BILLING_INSTALLED=1` it takes the install as it is. Without
either its cases skip. Run them with `p9/11` in `KN_SLICES`.

Slice p9/12's cases (built) need nothing new. `provisioning.spec.ts` builds
p9/07's node-admin fixture and p9/03's person at A and A1 with the `OIDC_*` variables p9/02 uses;
`ADMIN_TOKEN` writes `org-node-templates` (it needs `MANAGE_ORG_TREE`) and launches flows whose
runs end on a suspension. `offboarding.spec.ts` runs on `ADMIN_TOKEN`, which must hold `OFFBOARD_ORG_NODES` at a root
binding (System Administrator does) and be a signed-in session, not a PAT (p9/12 R58: fetching
the export and confirming the purge need one); with the `OIDC_*` variables it also signs in a
second System Administrator at the root for the requester-only cases, which skip without them: it offboards a subtree it
built twice, cancels the first while its purge is scheduled and purges the second, so it sets the
tenant's own `org-tree.offboarding.purge-delay-hours` to 1, then 0, and puts the old value back.
Its cases run in order (`test.describe.serial`). `OFFBOARDING_WAIT_MS` (120000) bounds each wait
for an export or a purge. The attachment case skips on a stack without kn-files; the member and
tenant B cases need those tokens. Run them with `p9/12` in `KN_SLICES`.

Slice p9/13's cases need nothing new: `console.spec.ts` builds p9/07's
node-admin fixture (`support/node-admin.ts`) and signs in one more person, a member at A1, with the
`OIDC_*` variables p9/02 uses. `ADMIN_TOKEN` writes `ui-hierarchies` rows and one `ui-routes` row
of the run (it needs `CUSTOMIZE_APPLICATION`) and deletes them; the route case waits up to 30 s for
the change to reach every pod. The suite grants the fixture's node-admin profile `VIEW_NODE_USAGE`
and revokes it in `afterAll`. The console's client rules (the tree's binding, usage and health,
the switcher) are kn-ui-core fixtures and the clients' unit tests, not cases here. Its first run
(2026-12-14, a local all-in-one test stack, `KN_PHASE=9
KN_SLICES=p9/01,p9/02,p9/03,p9/04,p9/05,p9/06,p9/07,p9/08,p9/10,p9/11,p9/13`, no tenant B, member or
platform token): its 13 cases passed, and over every file 212 passed and 90 skipped; `domains.spec.ts`
stopped at its headroom check (the stack's tier allows 25 custom domains).
It found one fault in the suite (the route row's name must start `tenant.`), one gap in the server
(p9/07 R33's profile `meta.label` was not built; p9/13 builds it), and two p9/05 cases that p9/13
R4 changes: `read-surfaces.spec.ts` names `profiles`, since `users` and `org-nodes` are now served
to a node admin.

Slice p9/14's cases are the gate's own ([spec](../../specs/p9/14-gate.md) R11–R31, C9). Each of
the four files builds its own gate tree (`support/gate-tree.ts`): root → A → {A1, A2 → A2-dept},
root → B → B1, three node types of the run, two collections (`gateCol`, one record per node, and
`workCol` for bulk jobs) and five people signed in through `OIDC_CLIENT_ID`: `pA`, `pA2`, `pDept`,
`pB` and `pDual` (A1 and B1), all System Administrator; `gate-matrix`, `gate-modules` and
`gate-escalation` also build `nodeAdminA`, a node admin at A whose ceiling is the run's reader
profile. Every expectation is computed from the tree's parent map and its live map of what sits
where (R13), never written by hand. The files need:

- `gate-matrix.spec.ts`: kn-files and kn-mcp installed in tenant A (its attachment and kn-mcp
  cases fail without them, they do not skip: the gate needs both). `QUIET_MS` (default 5000) is how
  long the realtime case listens, after the last message it expects, for one it must not get.
- `gate-modules.spec.ts`: the module fixture (`acceptance/modules/support/module-fixture.mjs`),
  which the stack reaches at `MODULE_FIXTURE_ORIGIN` (default `https://module-fixture:8443`): the
  p4 test overlay's `extra_hosts`, `KN_TLS_EXTRA_CA_FILE` with the test CA and the host in
  `net.egress.allowed-hosts`.
- `gate-escalation.spec.ts`: E10 also the switch client (`OIDC_SWITCH_*`), and skips without it.
- `gate-sessions.spec.ts`: the switch client (`OIDC_SWITCH_*`); every case skips without it.

`gate-modules`, `gate-escalation` and `gate-sessions` run in order (`test.describe.serial`), and
so does `gate-matrix`, in the spec's order (C9). The OIDC token client should issue tokens that
outlive a file's run (the gate's `kn-gate-tokens` client issues 7200 s ones): the matrix signs its
vantages in once, in `beforeAll`.

The isolation catalog, [`isolation.yaml`](isolation.yaml) (its schema
[`isolation.schema.json`](isolation.schema.json)), lists every surface that serves tenant data and
the case ids that prove each one isolates by node; `inventory/gen/isolation.py` checks that every
id it cites is a case of this suite, so a renamed case fails the check rather than leaving a claim
with no test.

Tenant A must give the suite room, and every file checks this in `beforeAll`
(`checkHeadroom`, spec §9 S9), failing at once with the reason:

- a tier above FREE: on FREE, `quota.max-org-nodes` is 1, the root alone (spec §5 Q1), so every
  case that builds a node would answer `QUOTA_EXCEEDED`;
- room for at least 20 more nodes under its effective `quota.max-org-nodes`;
- `quota.max-tree-depth` of at least 3 (the cases build reseller, customer and department levels);
- a `MEMBER_TOKEN` user who holds neither `VIEW_SETUP` nor `MANAGE_ORG_TREE` (Standard User
  does not): R20 lets `VIEW_SETUP` read nodes, so the permission cases would pass wrongly or
  fail. The check does not see this one; the case's assertions do.

One worker: the cases share tenant A's tree. Each builds its own subtree under tenant A's root,
with node type names that carry a per-run suffix, and deletes what it built, leaves first.

## Files

| File | Kind | Spec rules |
|---|---|---|
| `support/org-tree.ts` | shared environment, callers, HTTP and tree helpers | — |
| `tests/types.spec.ts` | Playwright `request` spec, slice p9/01 | p9/01 R1–R3, C1 |
| `tests/nodes.spec.ts` | Playwright `request` spec, slice p9/01 | p9/01 R6, R9, R10, R11, R13, R14, C2, C11, C12 |
| `tests/moves.spec.ts` | Playwright `request` spec, slice p9/01 | p9/01 R11, R12, C7, C11 |
| `tests/quotas.spec.ts` | Playwright `request` spec, slice p9/01; the limit cases need `PLATFORM_TOKEN` and `ALLOW_MUTATION=1` | p9/01 R15, R16, R23, C8 |
| `tests/permissions.spec.ts` | Playwright `request` spec, slice p9/01; needs `MEMBER_TOKEN` | p9/01 R5, R20, C9 |
| `tests/isolation.spec.ts` | Playwright `request` spec, slice p9/01; needs tenant B | p9/01 R6, R10, R11, R21 |
| `support/sign-in.ts` | the OIDC driver, claim links, users and assignments helpers (slice p9/02) | — |
| `tests/assignments.spec.ts` | Playwright `request` spec, slice p9/02; the member and tenant B cases need those tokens | p9/02 R1–R3, R5–R7, R10, C2, C3, C5 |
| `tests/sign-in.spec.ts` | Playwright `request` spec, slice p9/02; needs `OIDC_*` | p9/02 R11–R14, R16, R18, R27, C6, C11 |
| `tests/switch.spec.ts` | Playwright `request` spec, slice p9/02; needs `OIDC_ISSUER` and `OIDC_SWITCH_*`; one case needs `OIDC_REFRESH_*` | p9/02 R19–R21, R23, R27, R28, C9, C10, C12 |
| `tests/revocation.spec.ts` | Playwright `request` spec, slice p9/02; needs `OIDC_*` | p9/02 R29–R31, R34, C1, C7 |
| `support/reach.ts` | slice p9/03's fixture: root → A → {A1, A2}, and B; three collections (`node`, `node` with `down-and-up`, `tenant`); a person holding System Administrator at A and at A1 | — |
| `tests/reach.spec.ts` | Playwright `request` spec, slice p9/03; needs `OIDC_*` | p9/03 R9, R10, R16, R19, R23, R24, R26–R28, R37 |
| `tests/placement.spec.ts` | Playwright `request` spec, slice p9/03; needs `OIDC_*` | p9/03 R24–R26, R28, R30, R31 |
| `tests/surface.spec.ts` | Playwright `request` spec, slice p9/03; needs `OIDC_*` | p9/03 R13, R14, R17, R34–R37 |
| `tests/tagging.spec.ts` | Playwright `request` spec, slice p9/04; needs `OIDC_*`; the sweep reads `kn-protocol/generated/tree-operations.json` in place | p9/04 R4, R9, R11, R13, R14, R17–R19, C8 |
| `support/surfaces.ts` | slice p9/05's fixture: p9/03's tree and person, three tracked, searchable collections with a record at every node, metric and history helpers, and a small realtime socket | — |
| `tests/read-surfaces.spec.ts` | Playwright `request` spec, slice p9/05; needs `OIDC_*` | p9/05 R2, R5, R7, R9–R14, R16, R23–R25, R28 |
| `tests/realtime.spec.ts` | Playwright spec (WebSocket), slice p9/05; needs `OIDC_*`; the switch case `OIDC_SWITCH_*` | p9/05 R2, R17–R21 |
| `support/node-admin.ts` | slice p9/07's fixture: p9/03's tree, three profiles of the run and a node admin signed in bound at A | — |
| `tests/node-admin.spec.ts` | Playwright `request` spec, slice p9/07; needs `OIDC_*`; the branding case waits for p9/08 | p9/07 R1–R19, R27–R35 |
| `tests/node-invitations.spec.ts` | Playwright `request` spec, slice p9/07; needs `OIDC_*` | p9/07 R20–R23 |
| `support/branding.ts` | node values, the preview, themes, message sets and tokens bound at a node (slice p9/08) | — |
| `tests/node-settings.spec.ts` | Playwright `request` spec, slice p9/08; the member and tenant B cases need those tokens | p9/08 R1–R6, R22, C2, C3 |
| `tests/branding.spec.ts` | Playwright `request` spec, slice p9/08; needs `OIDC_*`; the foreign-node part needs tenant B | p9/08 R10–R12, R14–R16, R22, R23, C11 |
| `support/domains.ts` | custom domains, the DNS stand-in, and requests by `Host` and SNI (slice p9/10) | — |
| `tests/domains.spec.ts` | Playwright `request` spec, slice p9/10; the check cases need `DNS_STAND_IN_URL`; the quota case `PLATFORM_TOKEN`; the takeover and isolation cases tenant B | p9/10 R1–R12, R35, C2, C4, C16 |
| `tests/custom-hosts.spec.ts` | Playwright `request` spec, slice p9/10; needs `DNS_STAND_IN_URL`; the TLS cases `EDGE_TLS_URL`; the sign-in cases `OIDC_*` and `OIDC_SPA_CLIENT_ID` | p9/10 R6, R15, R19–R22, R24, R25, R27–R31, R35, C5–C10, C12, C14, C19 |
| `support/node-identity.ts` | email domains, node sign-in policy, a small Keycloak client, node-bound providers, and the sign-in page's discovery form (slice p9/09) | — |
| `tests/email-domains.spec.ts` | Playwright `request` spec, slice p9/09; the check cases need `DNS_STAND_IN_URL`; the member and tenant B cases need those tokens | p9/09 R1–R7, R9, R11, R23, R31, C1 |
| `tests/node-identity.spec.ts` | Playwright `request` spec, slice p9/09; needs `OIDC_*`; the federation cases Keycloak and `DNS_STAND_IN_URL`; the switch case `OIDC_SWITCH_*` | p9/09 R12, R14–R16, R18, R20–R24, R26–R29, C3–C9, C12, C15 |
| `support/async.ts` | flows, schedules, approvals, bulk jobs, kn-files, kn-mcp and the audit log, called at a binding (slice p9/06) | — |
| `tests/flows.spec.ts` | Playwright `request` spec, slice p9/06; needs `OIDC_*` | p9/06 R3, R4, R9–R11, R14, R16, R18, R19, R21–R25, R63 |
| `tests/async-surfaces.spec.ts` | Playwright `request` spec, slice p9/06; needs `OIDC_*` | p9/06 R26, R27, R29–R31, R33, R34, R49, R66 |
| `tests/files-mcp.spec.ts` | Playwright `request` spec, slice p9/06; needs `OIDC_*`; kn-files, or kn-mcp and slice p9/05, else its cases skip | p9/06 R50–R52, R54 |
| `tests/audit.spec.ts` | Playwright `request` spec, slice p9/06; needs `OIDC_*` | p9/06 R56, R57, R59, R60 |
| `support/node-quotas.ts` | node quotas, overrides, the usage read and record fills (slice p9/11) | — |
| `tests/node-quotas.spec.ts` | Playwright `request` spec, slice p9/11; needs `OIDC_*` | p9/11 R1–R8, R11, R13, R14, R29 |
| `tests/node-usage.spec.ts` | Playwright `request` spec, slice p9/11; needs `OIDC_*`; the permission case `MEMBER_TOKEN` | p9/11 R2, R11, R23–R26 |
| `tests/node-rate-shares.spec.ts` | Playwright `request` spec, slice p9/11; needs `OIDC_*`; the platform case `PLATFORM_TOKEN`, the admission case also `ALLOW_MUTATION=1` | p9/11 R17, R18, R20–R22 |
| `support/billing-node.ts` | kn-billing in tenant A for the node-plan cases: by `KN_BILLING_URL` through the module fixture, or `KN_BILLING_INSTALLED=1` (spec p9/14 C17) | — |
| `tests/node-billing.spec.ts` | Playwright `request` spec, slice p9/11; needs `OIDC_*` and `KN_BILLING_URL` (with `PLATFORM_TOKEN`) or `KN_BILLING_INSTALLED=1` | p9/11 R40, R42, R47 |
| `support/lifecycle.ts` | templates, provisions, offboardings, their export files (raw bytes, gzip JSON Lines) and tombstones (slice p9/12) | — |
| `tests/provisioning.spec.ts` | Playwright `request` spec, slice p9/12; needs `OIDC_*`; the member case `MEMBER_TOKEN` | p9/12 R1–R4, R6–R14, R16–R18, R20–R22, R56 |
| `tests/offboarding.spec.ts` | Playwright `request` spec, slice p9/12; `ADMIN_TOKEN` a signed-in session; the second-admin cases `OIDC_*`; the member and tenant B cases those tokens; the attachment case kn-files | p9/12 R22–R26, R28, R29, R31–R33, R35–R37, R39, R40, R43, R44, R48, R49, R51–R53, R56, R57 |
| `tests/console.spec.ts` | Playwright `request` spec, slice p9/13; needs `OIDC_*` | p9/13 R1–R7, R9, R10, R13–R15, R25, R26 |
| `support/run-secrets.ts` | registers the run's generated secrets (client secrets, presigned links, delegated and principal tokens) with the gate's secret inventory | p9/14 C8 |
| `support/gate-tree.ts` | slice p9/14's gate tree: seven nodes, two collections, five people and a node admin, the live map and the reach computed from the parent map | p9/14 R11–R13 |
| `support/module-node.ts` | slice p9/14's fixture module: a record subscription, a `self` acting route, a route with no `tree`, and an event a flow starts on | p9/14 R23–R27 |
| `tests/gate-matrix.spec.ts` | Playwright `request` spec (and WebSocket), slice p9/14; needs `OIDC_*`, kn-files and kn-mcp | p9/14 R14–R22 |
| `tests/gate-modules.spec.ts` | Playwright `request` spec, slice p9/14; needs `OIDC_*` and the module fixture | p9/14 R23–R27 |
| `tests/gate-escalation.spec.ts` | Playwright `request` spec, slice p9/14; needs `OIDC_*`; E10 `OIDC_SWITCH_*` | p9/14 R28 |
| `tests/gate-sessions.spec.ts` | Playwright `request` spec (and WebSocket), slice p9/14; needs `OIDC_*` and `OIDC_SWITCH_*` | p9/14 R29–R31 |
| `isolation.yaml`, `isolation.schema.json` | the isolation catalog and its schema | p9/14 |

## Inventory rows

| Test | Inventory rows | Tags |
|---|---|---|
| `tests/types.spec.ts` | `core.tenancy.org-tree` | `@p9-01` |
| `tests/nodes.spec.ts` | `core.tenancy.org-tree` | `@p9-01` |
| `tests/moves.spec.ts` | `core.tenancy.org-tree` | `@p9-01` |
| `tests/quotas.spec.ts` | `core.tenancy.org-tree` | `@p9-01` |
| `tests/permissions.spec.ts` | `core.tenancy.org-tree` | `@p9-01` |
| `tests/isolation.spec.ts` | `core.tenancy.org-tree` | `@p9-01` |
| `tests/assignments.spec.ts` | `core.authz.org-assignments` | `@p9-02` |
| `tests/sign-in.spec.ts` | `core.authz.org-assignments` | `@p9-02` |
| `tests/switch.spec.ts` | `core.authz.org-assignments` | `@p9-02` |
| `tests/revocation.spec.ts` | `core.authz.org-assignments` | `@p9-02` |
| `tests/reach.spec.ts` | `core.authz.org-reach` | `@p9-03` |
| `tests/range-key-scope.spec.ts` | `core.metadata.range-keys` | `@p9-03` |
| `tests/placement.spec.ts` | `core.authz.org-reach` | `@p9-03` |
| `tests/surface.spec.ts` | `core.authz.org-reach` | `@p9-03` |
| `tests/tagging.spec.ts` | `core.authz.org-reach` | `@p9-04` |
| `tests/read-surfaces.spec.ts` | `core.authz.org-reach` | `@p9-05` |
| `tests/realtime.spec.ts` | `core.authz.org-reach` | `@p9-05` |
| `tests/node-admin.spec.ts` | `core.authz.delegated-node-admin` | `@p9-07` |
| `tests/node-invitations.spec.ts` | `core.authz.delegated-node-admin` | `@p9-07` |
| `tests/node-settings.spec.ts` | `core.tenancy.org-node-settings` | `@p9-08` |
| `tests/branding.spec.ts` | `core.tenancy.org-node-settings` | `@p9-08` |
| `tests/domains.spec.ts` | `core.tenancy.custom-domains` | `@p9-10` |
| `tests/custom-hosts.spec.ts` | `edge.custom-domain-routing`, `core.tenancy.custom-domains` | `@p9-10` |
| `tests/email-domains.spec.ts` | `identity.node-sso` | `@p9-09` |
| `tests/node-identity.spec.ts` | `identity.node-sso` | `@p9-09` |
| `tests/flows.spec.ts` | `core.authz.org-reach` | `@p9-06` |
| `tests/async-surfaces.spec.ts` | `core.authz.org-reach` | `@p9-06` |
| `tests/files-mcp.spec.ts` | `core.authz.org-reach` | `@p9-06` |
| `tests/audit.spec.ts` | `core.authz.org-reach` | `@p9-06` |
| `tests/node-quotas.spec.ts` | `core.tenancy.org-node-quotas` | `@p9-11` |
| `tests/node-usage.spec.ts` | `core.tenancy.org-node-quotas` | `@p9-11` |
| `tests/node-rate-shares.spec.ts` | `core.tenancy.org-node-quotas` | `@p9-11` |
| `tests/node-billing.spec.ts` | `billing.org-node-plans` | `@p9-11` |
| `tests/provisioning.spec.ts` | `core.tenancy.org-node-lifecycle` | `@p9-12` |
| `tests/offboarding.spec.ts` | `core.tenancy.org-node-lifecycle` | `@p9-12` |
| `tests/console.spec.ts` | `shell.org-console` | `@p9-13` |
| `tests/gate-matrix.spec.ts` | `core.authz.org-reach` | `@p9-14` |
| `tests/gate-modules.spec.ts` | `core.authz.org-reach` | `@p9-14` |
| `tests/gate-escalation.spec.ts` | `core.authz.delegated-node-admin`, `core.authz.org-reach` | `@p9-14` |
| `tests/gate-sessions.spec.ts` | `core.authz.org-assignments` | `@p9-14` |
| `tests/reports.spec.ts` | `core.query.reports`, `core.reports.sharing` | `@p11-01`, `@p11-02` (`acceptance/gate/p11.yaml`'s, not `p9.yaml`'s) |
