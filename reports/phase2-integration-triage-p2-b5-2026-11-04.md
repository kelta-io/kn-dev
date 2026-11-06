# Phase 2 integration — p2-b4/p2-b5 findings (2026-11-04)

Follows [phase2-integration-triage-2026-11-04.md](phase2-integration-triage-2026-11-04.md). Nothing
here is a gate pass. Evidence: milestone runs 41822352889 (p2-b4) and 41843277751 (p2-b5), and a
local reproduction of p2-b5 all-in-one with relaxed secret-scan and gate-integrity checks (working
copy only, reverted, never committed; a local run is evidence, never a pass).

## Fixed since the first triage

| Finding | Cause | Fix |
|---|---|---|
| ~100 transient `403` after config writes | edge closed a tenant's policy snapshot until the reload published | kn-edge PR 31 (wait, then `503` + `Retry-After`), spec p2/14, kn-protocol 87 |
| Every suite after the NATS-outage test saw `Connection reset by peer` | Notify's delivery worker returned an error on a broker failure; as a critical task it stopped every `kn` replica | kn-notify PR 25 (`broker_outage_does_not_stop_the_worker`) |
| Candidate preparation failed 8 times | the Shell catalog lacked the 2 new components; the Formula source label; intermittent deploy-key SSH refusals; the Shell's kn-sdk-web pin vs the Node candidate | kn-shell 39/41, kn-sdk-web 42/43, kn-dev 282/283/284/286 (fetch retry) |
| CI hid all run output ("scan incomplete") | by design: a failed authentication-secret capture (here, failed sign-ins) leaves a `.capture-*` marker | none needed; it was a symptom |

## Counts

| Suite (all-in-one, local reproduction of p2-b5) | failed | before (p2 cohort 4970 run) |
|---|---|---|
| implemented-api | 7 | 36 |
| implemented-authz | 19 | 46 |
| implemented-platform | 2 | 2 |
| implemented-metadata-contract | 2 | 7 |
| reg-kn-api | 11 | 22 |
| reg-kn-platform | 8 | 12 |
| reg-kn-identity | 6 | 6 |
| reg-kn-edge, implemented-edge, implemented-identity | 0 | 1, 0, 0 |
| cohort-ui | 2 | 2 |

## Open defects, with the evidence level

1. **Product, fixed in kn-core PR 101:** a collection named `links` was accepted (spec p2/40 D7,
   C17). Afterwards `/api/me` and `/api/me/permissions` answered `500` for the tenant
   (`core-authz request failed: the attribute value at /attributes/objectPermissions has a member
   reserved by JSON:API`). That accounts for most of the `500`s in implemented-authz and the two
   `/api/me` cases of implemented-api. Verified in the logs and by the core unit test.
2. **Product, fixed in kn-core PR 101:** an unknown setting key's `404` lacked `source.parameter:
   key` (path) and `source.pointer: /data/attributes/key` (body); spec p1/04 C3, p2/40.
3. **Test cleanup, fixed in kn-dev PR 290:** fixture teardown deleted collections holding records
   without `?confirmDestructive=true` (six cases, `409 CONFIRMATION_REQUIRED`).
4. **Likely test drift from a security hardening (not yet verified):** the reg-kn-api tenant and
   platform-admin cases and the four reg-kn-identity claim-link cases answer `403` after the first
   `401 UNAUTHORIZED` ("a tenant admin cannot change its own tenant through the platform API",
   14:47:57). Spec 09b X19 revokes a token issued before the tenant's status changed, so a suite
   that suspends and reactivates a tenant and keeps its cached token fails every later call.
   To confirm: read the order in `reg-kn-api/results.json` and mint a fresh token after a status flip.
5. **Not diagnosed:** `query.aggregate.max-groups` and `query.include.max-resources` `404` on
   the suite's write only (a fresh stack accepts the same write); `quota.max-collections = null`
   `400 nullable`; `every listed operation is probed` needs a path resolver; `schemaHash` contains
   a space; `every served record agrees with its collection schema` overflows the stack;
   `GET on a write-only static path is 405` answers 200; `a body that is not an object is 400`;
   `reference: a LOOKUP to a record that does not exist` answers `'ref' is a relationship`;
   `a new password that breaks a rule` answers `409 CONFLICT` (the ABA fix may be too strict there);
   `a tenant that leaves ACTIVE loses every grant` (`TENANT_NOT_FOUND`); the two `cohort-ui`
   sign-in cases (`user-menu-button` not visible); `TENANT_CONCURRENCY_LIMIT` in
   `every committed write publishes exactly one event`.
6. **Split topology and sdk-node probe:** not reproduced locally yet.

## Next

Merge kn-core 101 and kn-dev 290, then bump core through Identity, Notify and `kn`, rebuild the
images and candidate (the chain used for p2-b5), rerun both topologies. Diagnose item 4 first: it is
about 20 cases.
