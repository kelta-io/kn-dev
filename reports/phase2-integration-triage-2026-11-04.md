# Phase 2 integration triage — run 41791575780 (cohort 4970)

> **Historical record.** This run failed; later cohorts passed milestones p2-b8 and p2-b9
> (`candidates/evidence/`). The candidate fixes and the Next section below are no longer open work.

Source: artifacts all-in-one 13304921605 and split 13305135991, run 1 only (both topologies
failed Run1). Counts are Playwright `unexpected` per suite; first-error signatures were
clustered by status/code. Nothing here is a pass claim. No case, assertion or frozen hash was
changed. Raw logs stay private (not committed).

## Per-suite failures (all-in-one / split)

| Suite | AIO | Split |
|---|---|---|
| implemented-api | 36 | 34 |
| implemented-authz | 46 | 41 |
| reg-kn-api | 22 | 24 |
| reg-kn-platform | 12 | 12 |
| implemented-platform | 2 | 15 |
| implemented-metadata-contract | 7 | 7 |
| reg-kn-identity | 6 | 1 |
| cohort-ui | 2 | 2 |
| reg-kn-edge | 1 | 0 |
| runtime-authz | 1 | 1 |
| implemented-edge, implemented-identity, direct-login-off | 0 | 0 |

## Cluster A — transient `403 Access denied` after config writes (about 100 per topology)

Evidence (verified in logs): the edge logs `route check errored; denied`, `authz.error`,
`tenant policy snapshot unusable: ready=true, usable=false, installed=N, minimum=N or N+1`.
Source: `kn-edge` `tenant_policies.rs` `check`. Every config event calls `invalidate`, which sets
`usable=false`; `reload` also calls `invalidate(tenant, 0)` before refetching from core, so even
an already-current snapshot is closed during the refetch. Denials are spread one or few per
second over minutes (not one stuck state). Paths: `/api/fields` 58, `/api/collections` 46,
`/api/profile-system-permissions` 32, `/api/profiles` 14.
Five reloads timed out (`edge-route-policies?minGeneration=0: no answer within 2000 ms`) and
then wait for the next event (`it reloads next`): a possible stuck tenant, not proven for any
failing case.

Spec p2/14 says fail closed with ordinary `403` and that healthy changes converge "within the
existing acceptance settle budget (default 5 s)". The suites write config and call at once.
Candidate fixes (a product-neutral design call, not yet chosen):
1. Edge request path awaits an in-flight refresh for a bounded, settings-backed time, then
   answers `503` + `Retry-After` (never serves the old grant; no request-side fill). Needs a
   p2/14 amendment, kn-edge change, unit tests for refused-after-timeout, and a cohort rebuild.
2. `reload` stops closing a snapshot whose generation already meets the minimum.
3. Setup-only suite helpers settle on 403 up to the budget. Only for fixture calls; never for
   authz-denial assertions.
Option 3 alone hides the product behavior and is not recommended.

## Cluster B — other failures (source triage not done; hypotheses only)

- `/api/notify*` `502 UPSTREAM_UNAVAILABLE` (split implemented-platform, 12): notify upstream
  unreachable in the split stack. Check split compose/route target.
- `/api/me`, `/api/me/permissions` `500` (authz, api): not diagnosed; read the core log.
- Settings `404 Setting 'query.aggregate.max-groups'` / `query.include.max-resources` and
  `query.page-size.default`, `db.tenant-tx.statement-timeout-ms` mismatches: the definitions are
  in kn-core `setting-definitions.json`; check whether the cohort image carries them.
- `links` accepted as a field/collection name (201) where the test expects refusal (D7, C17).
- 40 retired Phase 1 router-golden cases skip when JSON:API 40 is built (handoff).
- `filter[id][eq]` `400`, `CONFIRMATION_REQUIRED` 409 on delete with 100 records, `every listed
  operation is probed` needs path resolvers, `reg-kn-edge` new-tenant routable timeout,
  `reg-kn-identity` `TENANT_NOT_FOUND`, `cohort-ui` sign-in visibility (2): unclassified.
- Fixture `403` at `fixture principals`, grant cleanup: cluster A symptom until shown otherwise.

## Next

Pick cluster A option 1+2 (spec first), rebuild the exact-source graph through the strict
publisher flow, rerun; triage cluster B per case from source after A is gone, since A masks it.
